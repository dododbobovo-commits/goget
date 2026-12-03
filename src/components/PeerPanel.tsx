import { tr, trf } from "../i18n";
import { useEffect, useRef, useState } from "react";
import {
  FilePlus,
  FolderPlus,
  ShieldCheck,
  ShieldQuestion,
  Send,
  Unplug,
  Trash2,
  Pencil,
  Radio,
  Zap,
  ArrowLeft,
  Copy,
  AlertCircle,
  UserPlus,
  Users,
  Handshake,
} from "lucide-react";
import { OwnedRoom, PeerView, TransferView, api, shortId, peerLabel, FINISHED, isMobile } from "../api";
import { pickFiles, pickFolder, canPickFolder } from "../pick";
import { Avatar, Badge, Button, IconButton, Modal, Tabs, useAction, useToast } from "./ui";
import { TransferRow, attachmentsOf } from "./TransferRow";

export function PeerPanel({
  peer,
  transfers,
  rooms,
  onBack,
  tab,
  onTab,
}: {
  peer: PeerView;
  transfers: TransferView[];
  /** Rooms we own — a favourite can be invited into them. */
  rooms: OwnedRoom[];
  onBack?: () => void;
  tab: "files" | "chat";
  onTab: (t: "files" | "chat") => void;
}) {
  const toast = useToast();
  const [sending, run] = useAction();
  const [meeting, act] = useAction();
  const [showVerify, setShowVerify] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [confirmForget, setConfirmForget] = useState(false);
  const [toRoom, setToRoom] = useState(false);
  const connected = peer.state === "connected";

  const send = async (paths: string[]) => {
    if (!paths.length) return;
    await run(() => api.send(peer.id, paths), trf("Отправлено предложение: {who} увидит его на экране", { who: peer.name || tr("собеседнику") }));
  };

  // Ctrl+O = send files
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "o" && connected) {
        e.preventDefault();
        pickFiles().then(send);
      }
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  });

  const hasFinished = transfers.some((t) => FINISHED.includes(t.state));
  const attach = attachmentsOf(transfers);

  return (
    <div className="relative flex min-w-0 flex-1 flex-col bg-bg">
      {/* Header */}
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-line bg-panel px-3 max-sm:h-14">
        {onBack && (
          <IconButton label={tr("Назад")} onClick={onBack}>
            <ArrowLeft size={16} />
          </IconButton>
        )}
        <Avatar name={peer.name} id={peer.id} size={28} />
        <div className="min-w-0 flex-1 leading-tight">
          <div className="flex items-center gap-1">
            <span className="truncate font-semibold">{peerLabel(peer)}</span>
            <IconButton label={tr("Переименовать")} className="h-5 w-5 max-sm:h-8 max-sm:w-8" onClick={() => setRenaming(peer.name)}>
              <Pencil size={11} />
            </IconButton>
          </div>
          <button
            className="selectable flex cursor-pointer items-center gap-1 font-mono text-[11px] text-mute hover:text-dim"
            title={`${peer.id}\n${tr("Нажмите, чтобы скопировать")}`}
            onClick={async () => {
              await navigator.clipboard.writeText(peer.id);
              toast("ok", tr("ID собеседника скопирован"));
            }}
          >
            {shortId(peer.id)} <Copy size={10} />
          </button>
        </div>
        {peer.favorite && rooms.length > 0 && (
          <Button size="sm" variant="subtle" onClick={() => setToRoom(true)}>
            <Users size={13} /> <span className="max-sm:hidden">{tr("В комнату")}</span>
          </Button>
        )}
        {connected && <PathBadge path={peer.path} />}
        {peer.verified ? (
          <Badge tone="ok">
            <ShieldCheck size={12} /> <span className="max-sm:hidden">{tr("проверен")}</span>
          </Badge>
        ) : (
          <Button size="sm" variant="subtle" onClick={() => setShowVerify(true)} disabled={!peer.sas.length}>
            <ShieldQuestion size={13} className="text-warn" /> <span className="max-sm:hidden">{tr("Проверить")}</span>
          </Button>
        )}
        {connected ? (
          <IconButton label={tr("Завершить встречу")} onClick={() => api.disconnect(peer.id)}>
            <Unplug size={15} />
          </IconButton>
        ) : (
          peer.state === "disconnected" &&
          (peer.favorite ? (
            <Button
              size="sm"
              variant="primary"
              loading={meeting}
              title={tr("Личная встреча 1P21P: чат и файлы один на один. Собеседник получит заявку.")}
              onClick={() => act(() => api.connect(peer.id), tr("Заявка на встречу отправлена"))}
            >
              <Handshake size={13} /> <span className="max-sm:hidden">{tr("Встреча 1P21P")}</span>
            </Button>
          ) : (
            !peer.friendPending && (
              <Button size="sm" variant="primary" onClick={() => act(() => api.friendRequest(peer.id), tr("Заявка в избранное отправлена"))}>
                <UserPlus size={13} /> <span className="max-sm:hidden">{tr("В избранное")}</span>
              </Button>
            )
          ))
        )}
        <IconButton label={peer.favorite ? tr("Удалить из избранного") : tr("Удалить")} onClick={() => setConfirmForget(true)}>
          <Trash2 size={14} />
        </IconButton>
      </header>

      {!peer.verified && connected && peer.sas.length > 0 && (
        <button
          onClick={() => setShowVerify(true)}
          className="flex h-8 shrink-0 cursor-pointer items-center gap-2 border-b border-warn/25 bg-warn/8 px-3 text-left text-xs text-dim transition-colors hover:bg-warn/12 max-sm:h-10"
        >
          <ShieldQuestion size={13} className="shrink-0 text-warn" />
          <span className="truncate">{tr("Сверьте код с собеседником:")}</span>
          <span className="text-sm tracking-wider">{peer.sas.join(" ")}</span>
          <span className="ml-auto shrink-0 text-accent-text">{tr("Сверить →")}</span>
        </button>
      )}

      {peer.state === "disconnected" && peer.lastError && (
        <div className="flex shrink-0 items-start gap-2 border-b border-bad/25 bg-bad/8 px-3 py-2 text-xs text-bad">
          <AlertCircle size={13} className="mt-px shrink-0" />
          <span className="selectable">{peer.lastError}</span>
        </div>
      )}

      <Tabs
        value={tab}
        onChange={onTab}
        items={[
          { id: "files", label: `${tr("Файлы")}${transfers.length ? ` · ${transfers.length}` : ""}` },
          { id: "chat", label: tr("Чат"), badge: tab === "chat" ? 0 : unreadCount(peer) || undefined },
        ]}
      />

      {tab === "files" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex shrink-0 items-center gap-2 px-4 py-2.5">
            <Button variant="primary" loading={sending} onClick={() => pickFiles().then(send)} disabled={!connected}>
              <FilePlus size={14} />{tr(" Файлы")}
            </Button>
            {canPickFolder && (
              <Button variant="subtle" onClick={() => pickFolder().then(send)} disabled={!connected}>
                <FolderPlus size={14} />{tr(" Папка")}
              </Button>
            )}
            <span className="truncate text-xs text-mute max-sm:hidden">
              {connected
                ? isMobile
                  ? ""
                  : tr("или перетащите в окно · Ctrl+O")
                : peer.state === "connecting"
                  ? tr("устанавливаем защищённое соединение…")
                  : tr("собеседник не в сети")}
            </span>
            {hasFinished && (
              <button className="ml-auto shrink-0 cursor-pointer text-xs text-mute hover:text-ink" onClick={() => api.clearFinished()}>
                {tr("Очистить")}
              </button>
            )}
          </div>
          <div className="flex-1 space-y-1.5 overflow-y-auto px-4 pb-4">
            {transfers.length === 0 && (
              <div className="mx-auto max-w-xs pt-10 text-center text-xs leading-relaxed text-mute">
                {connected
                  ? tr("Передач пока нет. Выберите файлы — собеседник подтвердит скачивание.")
                  : peer.favorite
                    ? tr("Нажмите «Встреча 1P21P», чтобы позвать на личную встречу: чат и файлы один на один. Или пригласите в свою комнату.")
                    : peer.friendPending
                      ? tr("Заявка в избранное отправлена. Когда её примут, можно будет позвать на встречу или пригласить в комнату.")
                      : tr("Этот человек не в избранном. Отправьте заявку, чтобы встречаться и приглашать его в комнаты.")}
              </div>
            )}
            {transfers
              .filter((t) => !(t.replyTo && transfers.some((p) => p.id === t.replyTo)))
              .map((t) => (
                <TransferRow key={t.id} t={t} attachments={attach.get(t.id)} />
              ))}
          </div>
        </div>
      ) : (
        <Chat peer={peer} />
      )}

      {showVerify && (
        <Modal title={tr("Проверка собеседника")} onClose={() => setShowVerify(false)}>
          <p className="mb-3 text-[13px] leading-relaxed text-dim">
            {tr("Канал уже зашифрован. Проверка гарантирует, что ID не подменили при пересылке. Сравните код с тем, что видит собеседник, голосом или по видео.")}
          </p>
          <div className="mb-4 flex justify-center gap-3 rounded-[var(--radius-card)] bg-raised py-4 text-4xl">
            {peer.sas.map((s, i) => (
              <span key={i}>{s}</span>
            ))}
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="danger" onClick={() => setShowVerify(false)}>
              {tr("Не совпадает")}
            </Button>
            <Button
              variant="ok"
              onClick={async () => {
                await act(() => api.verify(peer.id), tr("Собеседник отмечен как проверенный"));
                setShowVerify(false);
              }}
            >
              <ShieldCheck size={14} />{tr(" Совпадает")}
            </Button>
          </div>
          <p className="mt-3 text-xs text-mute">{tr("Если код не совпадает — отключитесь и получите ID заново по надёжному каналу.")}</p>
        </Modal>
      )}

      {renaming !== null && (
        <Modal title={tr("Имя собеседника")} onClose={() => setRenaming(null)}>
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              await api.rename(peer.id, renaming.trim());
              setRenaming(null);
            }}
          >
            <input
              autoFocus
              autoComplete="off"
              value={renaming}
              maxLength={64}
              onChange={(e) => setRenaming(e.target.value)}
              className="selectable mb-3 h-9 w-full rounded-[var(--radius-ctl)] border border-line bg-bg px-3 outline-none focus:border-accent"
            />
            <div className="flex justify-end">
              <Button variant="primary" type="submit">
                {tr("Сохранить")}
              </Button>
            </div>
          </form>
        </Modal>
      )}

      {toRoom && <InviteToRoomModal peer={peer} rooms={rooms} onClose={() => setToRoom(false)} />}

      {confirmForget && (
        <Modal title={peer.favorite ? tr("Удалить из избранного?") : tr("Удалить?")} onClose={() => setConfirmForget(false)}>
          <p className="mb-4 text-[13px] text-dim">
            {tr("Встреча завершится, человек исчезнет из вашего списка, отметка «проверен» сбросится. Чтобы снова встречаться, понадобится новая заявка. Скачанные файлы останутся.")}
          </p>
          <div className="flex justify-end gap-2">
            <Button onClick={() => setConfirmForget(false)}>{tr("Отмена")}</Button>
            <Button variant="danger" onClick={() => api.forget(peer.id)}>
              <Trash2 size={13} />{tr(" Удалить")}
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

/** Pick one of our rooms to invite a favourite into. */
function InviteToRoomModal({ peer, rooms, onClose }: { peer: PeerView; rooms: OwnedRoom[]; onClose: () => void }) {
  const [busy, run] = useAction();
  return (
    <Modal title={trf("Пригласить {who}", { who: peerLabel(peer) })} onClose={onClose} width="max-w-sm">
      <div className="space-y-1">
        {rooms.map((r) => {
          const status = r.members.find((m) => m.id === peer.id)?.status;
          const taken = r.members.filter((m) => m.status !== "declined").length;
          const free = r.maxMembers - taken;
          const inside = status === "joined" || status === "invited";
          return (
            <div key={r.id} className="flex h-11 items-center gap-2 rounded-[var(--radius-ctl)] px-2 hover:bg-hover">
              <Users size={14} className="shrink-0 text-accent-text" />
              <div className="min-w-0 flex-1 leading-tight">
                <div className="truncate font-medium">{r.name}</div>
                <div className="text-[11px] text-mute">
                  {status === "joined" ? tr("уже в комнате") : status === "invited" ? tr("уже приглашён") : trf("свободно слотов: {n}", { n: Math.max(0, free) })}
                </div>
              </div>
              <Button
                size="sm"
                variant="primary"
                loading={busy}
                disabled={inside || free <= 0}
                onClick={async () => {
                  const ok = await run(() => api.inviteToRoom(r.id, [peer.id]), tr("Приглашение отправлено"));
                  if (ok !== undefined) onClose();
                }}
              >
                {tr("Пригласить")}
              </Button>
            </div>
          );
        })}
      </div>
    </Modal>
  );
}

// Unread = messages from the peer newer than the last time the chat tab was open.
const lastSeen: Record<string, number> = {};
export function markChatSeen(peer: PeerView) {
  lastSeen[peer.id] = Date.now();
}
export function unreadCount(peer: PeerView) {
  const since = lastSeen[peer.id] ?? 0;
  return peer.messages.filter((m) => !m.fromMe && m.ts > since).length;
}

function PathBadge({ path }: { path: string }) {
  if (path === "direct")
    return (
      <span title={tr("Прямое P2P-соединение")} aria-label={tr("напрямую")}>
        <Badge>
          <Zap size={11} className="text-ok" /> <span className="max-sm:hidden">{tr("напрямую")}</span>
        </Badge>
      </span>
    );
  return (
    <span title={tr("Через релей: он видит только зашифрованный трафик")} aria-label={path === "relay" ? tr("через релей") : tr("соединение…")}>
      <Badge>
        <Radio size={11} className="text-warn" /> <span className="max-sm:hidden">{path === "relay" ? tr("через релей") : tr("соединение…")}</span>
      </Badge>
    </span>
  );
}

function Chat({ peer }: { peer: PeerView }) {
  const [text, setText] = useState("");
  const endRef = useRef<HTMLDivElement>(null);
  const connected = peer.state === "connected";
  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
    markChatSeen(peer);
  }, [peer.messages.length, peer]);
  const submit = async () => {
    const t = text.trim();
    if (!t) return;
    setText("");
    await api.chat(peer.id, t).catch(() => setText(t));
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-1 space-y-1 overflow-y-auto px-4 py-3">
        {peer.messages.length === 0 && <div className="pt-10 text-center text-xs text-mute">{tr("Сообщения не сохраняются после закрытия программы")}</div>}
        {peer.messages.map((m, i) => (
          <div key={i} className={`flex animate-in ${m.fromMe ? "justify-end" : "justify-start"}`}>
            <div
              className={`selectable max-w-[75%] rounded-2xl px-3 py-1.5 text-[13px] leading-snug break-words whitespace-pre-wrap max-sm:max-w-[85%] ${
                m.fromMe ? "rounded-br-sm bg-accent text-white" : "rounded-bl-sm bg-raised"
              }`}
              title={new Date(m.ts).toLocaleTimeString()}
            >
              {m.text}
            </div>
          </div>
        ))}
        <div ref={endRef} />
      </div>
      <form
        className="flex shrink-0 gap-2 border-t border-line bg-panel p-2"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <input
          autoComplete="off"
          value={text}
          onChange={(e) => setText(e.target.value)}
          maxLength={4000}
          disabled={!connected}
          placeholder={connected ? tr("Сообщение…") : tr("Нет соединения")}
          aria-label={tr("Сообщение")}
          className="selectable h-8 min-w-0 flex-1 rounded-[var(--radius-ctl)] border border-line bg-bg px-3 text-[13px] outline-none focus:border-accent disabled:opacity-50 max-sm:h-10"
        />
        <Button variant="primary" type="submit" disabled={!connected || !text.trim()} className="w-8 px-0 max-sm:w-10">
          <Send size={14} />
        </Button>
      </form>
    </div>
  );
}
