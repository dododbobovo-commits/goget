// Design-review mode: when the UI is opened in a plain browser during development (no Tauri
// runtime), fake the backend with representative data so layouts can be checked at any width,
// e.g. the phone layout in a mobile viewport. Never included in production builds.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AppState } from "./api";

const id = (n: number) => n.toString(16).padStart(2, "0").repeat(32);
const now = Date.now();

const q = new URLSearchParams(location.search);
const P = { knock: null, friendRequest: false, friendPending: false } as const;
const T = { swarmLinks: null, fromPeers: null, feedback: null, replyTo: null, build: null } as const;

/** `?empty` = first start: no rooms, nobody in favourites. */
const state: AppState = q.has("empty")
  ? { online: true, homeRelay: "https://euc1-1.relay.n0.iroh.link/", maxPeers: 100, maxRoomMembers: 100, activePeers: 0, peers: [], transfers: [], rooms: [], joinedRooms: [], invites: [] }
  : {
      online: true,
      homeRelay: "https://euc1-1.relay.n0.iroh.link/",
      maxPeers: 100,
      maxRoomMembers: 100,
      activePeers: 2,
      peers: [
        { ...P, id: id(1), name: "Аня (QA)", state: "connected", sas: ["🦊", "🌵", "🚀", "🍓"], verified: true, isContact: true, path: "direct", messages: [{ fromMe: false, text: "Жду сборку 1.4", ts: now - 60000 }], lastError: null, favorite: true, invite: null },
        { ...P, id: id(2), name: "Миша", state: "disconnected", sas: ["🐼", "🔔", "🍀", "⚓"], verified: false, isContact: true, path: "", messages: [], lastError: null, favorite: true, invite: null },
        { ...P, id: id(3), name: "Телефон Pixel", state: q.has("incoming") ? "incoming" : "disconnected", knock: q.has("incoming") ? "meet" : null, sas: ["🐙", "🌈", "🎸", "🍕"], verified: false, isContact: true, path: "", messages: [], lastError: null, favorite: true, invite: null },
        { ...P, id: id(4), name: "Сервер CI", state: "disconnected", sas: ["🦉", "🍁", "⭐", "🚲"], verified: false, isContact: false, path: "", messages: [], lastError: null, favorite: false, invite: null, friendRequest: true },
        { ...P, id: id(5), name: "", state: "disconnected", sas: ["🐝", "🍋", "🎈", "🧭"], verified: false, isContact: false, path: "", messages: [], lastError: null, favorite: false, invite: null, friendPending: true },
      ],
      transfers: [
        { ...T, id: "t1", peerId: id(1), outgoing: true, name: "game-1.4.0-win64.zip", fileCount: 1, total: 734003200, transferred: 412000000, bytesPerSec: 38_400_000, state: "active", error: null, manifestHash: "a1b2c3".repeat(10) + "abcd", signatureOk: null, savedPath: null, createdAt: now - 20000, batch: "b1", room: "r1", swarmLinks: 3 },
        { ...T, id: "t2", peerId: id(2), outgoing: true, name: "game-1.4.0-win64.zip", fileCount: 1, total: 734003200, transferred: 120000000, bytesPerSec: 9_000_000, state: "active", error: null, manifestHash: null, signatureOk: null, savedPath: null, createdAt: now - 20000, batch: "b1", room: "r1", swarmLinks: 2 },
        { ...T, id: "t13", peerId: id(3), outgoing: true, name: "game-1.4.0-win64.zip", fileCount: 1, total: 734003200, transferred: 0, bytesPerSec: 0, state: "waiting", error: null, manifestHash: null, signatureOk: null, savedPath: null, createdAt: now - 20000, batch: "b1", room: "r1" },
        { ...T, id: "t3", peerId: id(1), outgoing: false, name: "crash-logs", fileCount: 14, total: 2_400_000, transferred: 0, bytesPerSec: 0, state: "incoming", error: null, manifestHash: "9f8e7d".repeat(10) + "ffff", signatureOk: true, savedPath: null, createdAt: now - 5000, batch: null, room: null },
        { ...T, id: "t4", peerId: id(1), outgoing: true, name: "hotfix-1.3.9.apk", fileCount: 1, total: 58_000_000, transferred: 58_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 600000, batch: null, room: null },
        { ...T, id: "t7", peerId: id(1), outgoing: true, name: "game-1.3.9-win64.zip", fileCount: 1, total: 701_000_000, transferred: 701_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 7200000, batch: "b0", room: "r1", feedback: { verdict: "fail", text: "Вылет при загрузке 3-го уровня (Win 11, RTX 3060). Шаги: новая игра → пропустить заставку → уровень 3. Лог приложил.", ts: now - 3000000, delivered: true } },
        { ...T, id: "t8", peerId: id(2), outgoing: true, name: "game-1.3.9-win64.zip", fileCount: 1, total: 701_000_000, transferred: 701_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 7200000, batch: "b0", room: "r1", feedback: { verdict: "pass", text: "Прошёл всё, ок", ts: now - 2000000, delivered: true } },
        { ...T, id: "t9", peerId: id(3), outgoing: true, name: "game-1.3.9-win64.zip", fileCount: 1, total: 701_000_000, transferred: 701_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 7200000, batch: "b0", room: "r1" },
        { ...T, id: "t10", peerId: id(1), outgoing: false, name: "crash-2026-12-03.log", fileCount: 1, total: 48_000, transferred: 0, bytesPerSec: 0, state: "incoming", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 2900000, batch: null, room: "r1", replyTo: "t7" },
        { ...T, id: "t11", peerId: id(2), outgoing: false, name: "tools-2.0.zip", fileCount: 1, total: 300_000_000, transferred: 300_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: "/tmp/tools-2.0.zip", createdAt: now - 900000, batch: null, room: "r2", build: { version: "2.0.0", notes: "Новый установщик. Проверьте установку без прав администратора и обновление поверх 1.9." }, feedback: { verdict: "note", text: "Работает, но установщик просит права администратора", ts: now - 800000, delivered: false } },
        { ...T, id: "t12", peerId: id(2), outgoing: false, name: "tools-1.9.zip", fileCount: 1, total: 290_000_000, transferred: 290_000_000, bytesPerSec: 0, state: "done", error: null, manifestHash: null, signatureOk: true, savedPath: "/tmp/tools-1.9.zip", createdAt: now - 1900000, batch: null, room: "r2" },
        { ...T, id: "t6", peerId: id(2), outgoing: false, name: "tools-2.1.zip", fileCount: 1, total: 310_000_000, transferred: 190_000_000, bytesPerSec: 21_000_000, state: "active", error: null, manifestHash: null, signatureOk: true, savedPath: null, createdAt: now - 30000, batch: null, room: "r2", swarmLinks: 4, fromPeers: 120_000_000 },
      ],
      rooms: [
        {
          id: "r1",
          name: "QA сборка 1.4",
          created: now - 3600000,
          maxMembers: 20,
          giveLatest: true,
          members: [
            { id: id(1), status: "joined" },
            { id: id(2), status: "joined" },
            { id: id(3), status: "invited" },
          ],
        },
      ],
      joinedRooms: [{ id: "r2", name: "Мишины тесты", owner: id(2), members: 3 }],
      invites: q.has("invite") ? [{ roomId: "r3", name: "Бета для iOS", from: id(1), members: 5 }] : [],
    };

export function installDevMock() {
  mockWindows("main");
  mockIPC((cmd) => {
    switch (cmd) {
      case "get_identity":
        return { id: id(9), name: "Я", firstRun: false };
      case "get_state":
        return state;
      case "get_settings":
        return { name: "Я", downloadDir: "/storage/emulated/0/Download/GoGet", relayUrl: "", relayOnly: false, updateUrl: "", checkUpdates: true, stealth: false, proxyUrl: "", updateViaProxy: false };
      case "update_available_source":
        return true;
      case "check_update":
        return { version: "0.9.1", notes: "Исправления" };
      case "app_version":
        return "0.9.0";
      case "send_feedback":
        return false;
      case "get_id_qr":
        return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#fff"/><rect x="1" y="1" width="3" height="3"/><rect x="6" y="1" width="3" height="3"/><rect x="1" y="6" width="3" height="3"/></svg>`;
      case "plugin:event|listen":
        return 1;
      case "plugin:notification|is_permission_granted":
        return true;
      default:
        return null;
    }
  });
}
