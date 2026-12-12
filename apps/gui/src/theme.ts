// Light or dark: the system's choice unless the user picks one. The resolved theme is an
// attribute on <html>, so the styles and the charts read the same source.

import { getCurrentWindow } from "@tauri-apps/api/window";
import { useSyncExternalStore } from "react";
import { inTauri } from "./api";

export type Theme = "light" | "dark";
export type ThemeChoice = "auto" | Theme;

const STORAGE = "ufo.theme";
const systemDark = window.matchMedia("(prefers-color-scheme: dark)");
const listeners = new Set<() => void>();

let choice: ThemeChoice = storedTheme();

export function storedTheme(): ThemeChoice {
  const value = localStorage.getItem(STORAGE);
  return value === "light" || value === "dark" ? value : "auto";
}

function resolved(): Theme {
  if (choice !== "auto") return choice;
  return systemDark.matches ? "dark" : "light";
}

/** Sets the attribute before telling the charts, which read their colors from the styles. */
function apply(): void {
  document.documentElement.dataset.theme = resolved();
  for (const listener of listeners) listener();
}

/** The title bar and native menus; `null` hands them back to the system. */
function applyToWindow(): void {
  if (!inTauri) return;
  void getCurrentWindow()
    .setTheme(choice === "auto" ? null : choice)
    .catch(() => undefined);
}

export function startTheme(): void {
  systemDark.addEventListener("change", apply);
  apply();
  if (choice !== "auto") applyToWindow();
}

export function chooseTheme(next: ThemeChoice): void {
  choice = next;
  if (next === "auto") localStorage.removeItem(STORAGE);
  else localStorage.setItem(STORAGE, next);
  apply();
  applyToWindow();
}

export function useTheme(): Theme {
  return useSyncExternalStore((notify) => {
    listeners.add(notify);
    return () => listeners.delete(notify);
  }, resolved);
}
