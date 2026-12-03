import { tr } from "./i18n";
import { open } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import { isMobile } from "./api";

/** Pick files to send. On Android the backend shows the system picker and imports the files. */
export async function pickFiles(): Promise<string[]> {
  if (isMobile) return invoke<string[]>("pick_files_native");
  const r = await open({ multiple: true, directory: false, title: tr("Выберите файлы для отправки") });
  if (!r) return [];
  return Array.isArray(r) ? r : [r];
}

/** Folder picking is desktop-only (Android's picker does not hand out whole directory trees). */
export const canPickFolder = !isMobile;

export async function pickFolder(): Promise<string[]> {
  const r = await open({ multiple: false, directory: true, title: tr("Выберите папку для отправки") });
  if (!r) return [];
  return Array.isArray(r) ? r : [r];
}
