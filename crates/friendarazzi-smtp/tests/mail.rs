//! The adapter's envelope and MIME parts are asserted without a relay: recipient, subject,
//! plain-text + HTML parts, and `List-Unsubscribe` headers are checked directly.

use std::time::Duration;

use friendarazzi_core::{
    domain::{CaptureId, EmailAdresse, GameId},
    ports::{Mail, MailError, MailSender},
};
use friendarazzi_smtp::{SmtpKonfiguration, SmtpMailSender};
use lettre::message::header::Subject;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};
use uuid::Uuid;

fn absender() -> EmailAdresse {
    EmailAdresse::normalisiert("noreply@friendarazzi.app").expect("static address is valid")
}

fn sender() -> SmtpMailSender {
    let mut konfiguration = SmtpKonfiguration::mailpit(absender());
    konfiguration.frontend_basis_url = "https://friendarazzi.app".to_owned();
    SmtpMailSender::neu(konfiguration).expect("mailpit relay builds")
}

#[test_log::test(tokio::test)]
async fn die_nachricht_trägt_empfänger_betreff_klartext_und_html() {
    let sender = sender();
    let mail = Mail::email_bestätigung(
        EmailAdresse::normalisiert("anna@muster.at").expect("address is valid"),
        "abc",
    );

    let nachricht = sender.baue_nachricht(&mail).expect("the message builds");

    let empfänger: Vec<String> = nachricht
        .envelope()
        .to()
        .iter()
        .map(|adresse| adresse.to_string())
        .collect();
    assert_eq!(empfänger, vec!["anna@muster.at".to_owned()]);

    let betreff = nachricht
        .headers()
        .get::<Subject>()
        .expect("the subject header is set");
    assert_eq!(
        betreff,
        Subject::from("Bestätige deine E-Mail-Adresse".to_owned())
    );

    let roh = String::from_utf8_lossy(&nachricht.formatted()).into_owned();
    assert!(roh.contains("Content-Type: multipart/alternative"), "{roh}");
    assert!(roh.contains("Content-Type: text/plain"), "{roh}");
    assert!(roh.contains("Content-Type: text/html"), "{roh}");
    let rumpf = entfalte_quoted_printable(&roh);
    assert!(
        rumpf.contains("https://friendarazzi.app/registrierung/bestaetigen?token=abc"),
        "der Link steht unversehrt im Rumpf: {rumpf}"
    );
    assert!(!roh.contains("List-Unsubscribe:"));
}

#[test_log::test(tokio::test)]
async fn benachrichtigungs_mail_trägt_list_unsubscribe_header_und_html_details() {
    let sender = sender();
    let gid = GameId(Uuid::nil());
    let cid = CaptureId(Uuid::nil());
    let mail = Mail::aufnahme_hochgeladen(
        EmailAdresse::normalisiert("anna@muster.at").expect("address is valid"),
        gid,
        "Sommerfest",
        cid,
        "Max",
        Some("Anna".to_owned()),
        Some("Lacht laut".to_owned()),
        false,
        "unsub-123",
    );

    let nachricht = sender.baue_nachricht(&mail).expect("the message builds");
    let roh = String::from_utf8_lossy(&nachricht.formatted()).into_owned();
    assert!(
        roh.contains("List-Unsubscribe: <https://friendarazzi.app/abbestellen?token=unsub-123>"),
        "{roh}"
    );
    assert!(!roh.contains("List-Unsubscribe-Post:"));
    let rumpf = entfalte_quoted_printable(&roh);
    assert!(rumpf.contains("Lacht laut"));
    assert!(rumpf.contains("NEUER SCHNAPPSCHUSS"));
}

/// A message that cannot even be built is a delivery failure, never a panic and never a
/// silent success: the use case logs it and the request still answers (NFR-5).
#[test_log::test(tokio::test)]
async fn eine_ungültige_adresse_ist_ein_zustellungsfehler() {
    let sender = sender();
    // `EmailAdresse` only checks for `@` and `.`; the space makes the mailbox unparseable.
    let mail = Mail::email_bestätigung(
        EmailAdresse::normalisiert("anna muster@muster.at").expect("domain address is lenient"),
        "abc",
    );

    let fehler = sender
        .baue_nachricht(&mail)
        .expect_err("die Adresse lässt sich nicht als Mailbox parsen");
    assert!(matches!(fehler.current_context(), MailError::Zustellung));
}

#[test_log::test(tokio::test)]
async fn pruefe_verbindung_schliesst_jede_probe_verbindung_mit_quit() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock SMTP port");
    let port = listener.local_addr().expect("mock port").port();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                if write_half
                    .write_all(b"220 localhost ESMTP\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let mut verbs = Vec::new();
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let verb = line
                                .split_whitespace()
                                .next()
                                .unwrap_or_default()
                                .to_ascii_uppercase();
                            verbs.push(verb.clone());
                            let reply: &[u8] = match verb.as_str() {
                                "EHLO" => b"250-localhost\r\n250 OK\r\n",
                                "NOOP" => b"250 OK\r\n",
                                "QUIT" => {
                                    let _ = write_half.write_all(b"221 Bye\r\n").await;
                                    break;
                                }
                                _ => b"500 Unknown command\r\n",
                            };
                            if write_half.write_all(reply).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = tx.send(verbs);
            });
        }
    });

    let mut konfiguration = SmtpKonfiguration::mailpit(absender());
    konfiguration.port = port;
    let sender = SmtpMailSender::neu(konfiguration).expect("mock relay builds");

    for _ in 0..3 {
        sender
            .prüfe_verbindung()
            .await
            .expect("probe against mock SMTP relay succeeds");
        let verbs = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("probe closes connection promptly")
            .expect("mock SMTP connection recorded");
        assert_eq!(verbs, vec!["EHLO", "NOOP", "QUIT"]);
    }

    server.abort();
}

/// Undo `quoted-printable`: soft line breaks and `=XX` escapes both have to go before a
/// link can be compared.
fn entfalte_quoted_printable(nachricht: &str) -> String {
    let rumpf = nachricht
        .split_once("\r\n\r\n")
        .map(|(_, rumpf)| rumpf)
        .unwrap_or(nachricht);
    let ohne_umbruch = rumpf.replace("=\r\n", "");

    let bytes = ohne_umbruch.as_bytes();
    let mut ergebnis = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'='
            && i + 2 < bytes.len()
            && let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            ergebnis.push(byte);
            i += 3;
            continue;
        }
        ergebnis.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&ergebnis).into_owned()
}
