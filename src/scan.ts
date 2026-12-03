import { isMobile } from "./api";

/** The camera scanner exists only in the phone build. */
export const canScan = isMobile;

const ID_RE = /\b[0-9a-f]{64}\b/i;

/**
 * Open the camera and return the GoGet id found in a QR code, or null if cancelled.
 * Throws a readable error if the code is not a GoGet id or camera access was denied.
 */
export async function scanPeerId(): Promise<string | null> {
  const { scan, Format, checkPermissions, requestPermissions } = await import("@tauri-apps/plugin-barcode-scanner");
  let perm = await checkPermissions();
  if (perm !== "granted") perm = await requestPermissions();
  if (perm !== "granted") throw new Error("Нет доступа к камере — разрешите его в настройках Android");
  try {
    const r = await scan({ formats: [Format.QRCode], windowed: false });
    const m = r?.content?.match(ID_RE);
    if (!m) throw new Error("Это не QR-код GoGet");
    return m[0].toLowerCase();
  } catch (e) {
    const msg = String(e);
    if (/cancel/i.test(msg)) return null;
    throw e;
  }
}
