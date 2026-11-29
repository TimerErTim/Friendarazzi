"use client";

import { LayoutGrid, List, Pin } from "lucide-react";

import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { HuntViewMode } from "@/lib/board-grouping";
import { cn } from "@/lib/cn";

export function HuntViewToggle({
  value,
  onValueChange,
  pinnedCount,
  ariaLabel,
}: {
  value: HuntViewMode;
  onValueChange: (next: string) => void;
  pinnedCount: number;
  ariaLabel: string;
}) {
  const tabClassName =
    "gap-1.5 whitespace-nowrap px-2.5 text-xs sm:gap-2 sm:px-3.5 sm:text-sm";

  return (
    <ToggleGroup
      type="single"
      value={value}
      onValueChange={onValueChange}
      aria-label={ariaLabel}
      className="flex-nowrap"
    >
      <ToggleGroupItem
        value="grid"
        aria-label="Brett-Ansicht"
        className={tabClassName}
      >
        <LayoutGrid className="size-4 shrink-0" aria-hidden="true" />
        <span>Brett</span>
      </ToggleGroupItem>
      <ToggleGroupItem
        value="list"
        aria-label="Liste nach Zielperson"
        className={tabClassName}
      >
        <List className="size-4 shrink-0" aria-hidden="true" />
        <span>Nach Ziel</span>
      </ToggleGroupItem>
      <ToggleGroupItem
        value="focus"
        aria-label="Fokus-Liste"
        className={tabClassName}
      >
        <Pin
          className={cn(
            "size-4 shrink-0 rotate-45",
            value === "focus" ? "fill-current" : "fill-info text-info",
          )}
          aria-hidden="true"
        />
        <span>Fokus</span>
        {pinnedCount > 0 ? (
          <span className="font-mono text-[11px] tabular-nums sm:text-xs">
            ({pinnedCount})
          </span>
        ) : null}
      </ToggleGroupItem>
    </ToggleGroup>
  );
}
