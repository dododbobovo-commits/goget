import { tr } from "./i18n";
import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export type PeerState = "connecting" | "incoming" | "connected" | "disconnected";

export interface ChatMessage {
  fromMe: boolean;
  text: string;
  ts: number;
}

export type MemberStatus = "invited" | "joined" | "declined";

/** A room we created. */
export interface OwnedRoom {
  id: string;
  name: string;
  created: number;
  /** Slots chosen at creation (1..100); invited + joined members count towards it. */
  maxMembers: number;
  members: { id: string; status: MemberStatus }[];
  /** Newcomers automatically get the latest build handed out in this room. */
  giveLatest: boolean;
}

/** A room someone else owns and we joined. */
export interface JoinedRoom {
  id: string;
  name: string;
  owner: string;
  members: number;
}

/** An invitation waiting for our answer. */
export interface RoomInvite {
  roomId: string;
  name: string;
  from: string;
  members: number;
}

export interface PeerView {
  id: string;
  name: string;
  state: PeerState;
  /** Short authentication string: emoji both sides must see identically. */
  sas: string[];
  verified: boolean;
  isContact: boolean;
  /** "direct" | "relay" | "unknown" | "" */
  path: string;
  messages: ChatMessage[];
  lastError: string | null;
  /** Mutual favourite: both accepted a friend request. */
  favorite: boolean;
  /** Set while this peer knocks with a room invitation. */
  invite: { room: string; name: string } | null;
  /** What an incoming knock asks for (only while state is "incoming"). */
  knock: "meet" | "room" | "connect" | null;
  /** This peer asks to be added to favourites. */
  friendRequest: boolean;
  /** We sent this peer a friend request and wait for the answer. */
  friendPending: boolean;
}

export type TransferState =
  | "waiting"
  | "preparing"
  | "offered"
  | "incoming"
  | "queued"
  | "active"
  | "verifying"
  | "done"
  | "declined"
  | "cancelled"
  | "failed";

/** Tester's answer to a build. */
export type Verdict = "pass" | "fail" | "note";

/** Version and "what to test" notes attached to a room hand-out. */
export interface BuildInfo {
  version: string;
  notes: string;
}

export interface Feedback {
  verdict: Verdict;
  text: string;
  ts: number;
  /** Our own answer reached the sender (false = will be sent on the next connection). */
  delivered: boolean;
}

export interface TransferView {
  id: string;
  peerId: string;
  outgoing: boolean;
  name: string;
  fileCount: number;
  total: number;
  transferred: number;
  bytesPerSec: number;
  state: TransferState;
  error: string | null;
  manifestHash: string | null;
  signatureOk: boolean | null;
  savedPath: string | null;
  createdAt: number;
  batch: string | null;
  room: string | null;
  /** Room hand-outs (swarm): members we exchange pieces with right now. */
  swarmLinks: number | null;
  /** Swarm downloads: bytes that came from other members, not from the owner. */
  fromPeers: number | null;
  /** Answer to this build: received (outgoing) or given by us (incoming). */
  feedback: Feedback | null;
  /** Attachments to an answer: id of the build they belong to. */
  replyTo: string | null;
  /** Version and notes from the room owner (room hand-outs). */
  build: BuildInfo | null;
}

export interface Identity {
  id: string;
  name: string;
  firstRun: boolean;
}

export interface Settings {
  name: string;
  downloadDir: string;
  /** Empty string = public relays. */
  relayUrl: string;
  /** Never connect directly: peers see only the relay, not our IP. Applied on restart. */
  relayOnly: boolean;
  /** Relay only + no mDNS + no plain-DNS peer lookups. Applied on restart. */
  stealth: boolean;
  /** HTTP proxy for the relay connection (http://host:port); empty = none. */
  proxyUrl: string;
  /** Fetch updates through proxyUrl as well. */
  updateViaProxy: boolean;
  /** Own latest.json URL; empty = the project's GitHub Releases built into the app. */
  updateUrl: string;
  /** Check for a new version at start. */
  checkUpdates: boolean;
}

export interface UpdateInfo {
  version: string;
  notes: string | null;
}

export interface AppState {
  online: boolean;
  homeRelay: string | null;
  maxPeers: number;
  maxRoomMembers: number;
  activePeers: number;
  peers: PeerView[];
  transfers: TransferView[];
  rooms: OwnedRoom[];
  joinedRooms: JoinedRoom[];
  invites: RoomInvite[];
}

export const api = {
  identity: () => invoke<Identity>("get_identity"),
  idQrSvg: () => invoke<string>("get_id_qr"),
  state: () => invoke<AppState>("get_state"),
  settings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  /** 1P21P meeting with a favourite (or reconnect between a room owner and a member). */
  connect: (peerId: string) => invoke<void>("connect_peer", { peerId }),
  /** Ask someone to add each other to favourites. */
  friendRequest: (peerId: string) => invoke<void>("friend_request", { peerId }),
  respondFriend: (peerId: string, accept: boolean) => invoke<void>("respond_friend", { peerId, accept }),
  disconnect: (peerId: string) => invoke<void>("disconnect_peer", { peerId }),
  respondConnection: (peerId: string, accept: boolean) => invoke<void>("respond_connection", { peerId, accept }),
  verify: (peerId: string) => invoke<void>("verify_peer", { peerId }),
  forget: (peerId: string) => invoke<void>("forget_peer", { peerId }),
  rename: (peerId: string, name: string) => invoke<void>("rename_peer", { peerId, name }),
  send: (peerId: string, paths: string[]) => invoke<string>("send_paths", { peerId, paths }),
  /** Room hand-outs reach offline members later (state "waiting"). */
  sendToMany: (peerIds: string[], paths: string[], room: string | null, build: BuildInfo | null = null) =>
    invoke<string[]>("send_to_many", { peerIds, paths, room, build }),
  createRoom: (name: string, maxMembers: number) => invoke<string>("create_room", { name, maxMembers }),
  setRoomSlots: (room: string, maxMembers: number) => invoke<void>("set_room_slots", { room, maxMembers }),
  /** Newcomers automatically get the room's latest build. */
  setRoomGiveLatest: (room: string, on: boolean) => invoke<void>("set_room_give_latest", { room, on }),
  renameRoom: (room: string, name: string) => invoke<void>("rename_room", { room, name }),
  deleteRoom: (room: string) => invoke<void>("delete_room", { room }),
  inviteToRoom: (room: string, invitees: string[]) => invoke<void>("invite_to_room", { room, invitees }),
  kickMember: (room: string, peerId: string) => invoke<void>("kick_member", { room, peerId }),
  respondInvite: (room: string, accept: boolean) => invoke<void>("respond_invite", { room, accept }),
  setFavorite: (peerId: string, favorite: boolean) => invoke<void>("set_favorite", { peerId, favorite }),
  /** Answer a received build. Resolves to whether the answer already reached the sender. */
  sendFeedback: (transferId: string, verdict: Verdict, text: string, paths: string[]) =>
    invoke<boolean>("send_feedback", { transferId, verdict, text, paths }),
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  appVersion: () => invoke<string>("app_version"),
  /** Whether this build knows where to look for updates. */
  updateSource: () => invoke<boolean>("update_available_source"),
  /** Writes a report into the downloads folder, resolves to its path. */
  saveDiagnostics: () => invoke<string>("save_diagnostics"),
  /** Answers of a hand-out as "csv" or "md" in the downloads folder, resolves to its path. */
  exportAnswers: (transferIds: string[], format: "csv" | "md") => invoke<string>("export_answers", { transferIds, format }),
  respondOffer: (transferId: string, accept: boolean) => invoke<void>("respond_offer", { transferId, accept }),
  cancel: (transferId: string) => invoke<void>("cancel_transfer", { transferId }),
  clearFinished: () => invoke<void>("clear_finished"),
  chat: (peerId: string, text: string) => invoke<void>("send_chat", { peerId, text }),
  openPath: (path: string) => invoke<void>("open_received", { path }),
  onState: (cb: (s: AppState) => void): Promise<UnlistenFn> => listen<AppState>("state", (e) => cb(e.payload)),
};

export const isMobile = /Android|iPhone|iPad/i.test(navigator.userAgent);

export const FINISHED: TransferState[] = ["done", "declined", "cancelled", "failed"];

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} ${tr("Б")}`;
  const units = [tr("КБ"), tr("МБ"), tr("ГБ"), tr("ТБ")];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

export function shortId(id: string): string {
  return id.length > 12 ? `${id.slice(0, 4)}…${id.slice(-4)}` : id;
}

export function peerLabel(p: Pick<PeerView, "name" | "id">): string {
  return p.name || shortId(p.id);
}

export function errText(e: unknown): string {
  return String(e).replace(/^Error:\s*/, "");
}
