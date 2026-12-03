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
  sendToMany: (peerIds: string[], paths: string[], room: string | null) =>
    invoke<string[]>("send_to_many", { peerIds, paths, room }),
  createRoom: (name: string, maxMembers: number) => invoke<string>("create_room", { name, maxMembers }),
  setRoomSlots: (room: string, maxMembers: number) => invoke<void>("set_room_slots", { room, maxMembers }),
  renameRoom: (room: string, name: string) => invoke<void>("rename_room", { room, name }),
  deleteRoom: (room: string) => invoke<void>("delete_room", { room }),
  inviteToRoom: (room: string, invitees: string[]) => invoke<void>("invite_to_room", { room, invitees }),
  kickMember: (room: string, peerId: string) => invoke<void>("kick_member", { room, peerId }),
  respondInvite: (room: string, accept: boolean) => invoke<void>("respond_invite", { room, accept }),
  setFavorite: (peerId: string, favorite: boolean) => invoke<void>("set_favorite", { peerId, favorite }),
  /** Answer a received build. Resolves to whether the answer already reached the sender. */
  sendFeedback: (transferId: string, verdict: Verdict, text: string, paths: string[]) =>
    invoke<boolean>("send_feedback", { transferId, verdict, text, paths }),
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
  if (n < 1024) return `${n} Б`;
  const units = ["КБ", "МБ", "ГБ", "ТБ"];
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
