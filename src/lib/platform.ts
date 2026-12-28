import { invoke } from "@tauri-apps/api/core";

/** Set before the first render; see main.tsx. */
export let isWindows = false;

export async function detectPlatform() {
  isWindows = (await invoke<string>("platform")) === "windows";
}

/** The word people know from their desktop. */
export const trashName = () => (isWindows ? "Recycle Bin" : "Trash");
