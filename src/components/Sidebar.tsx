import { tr, trf } from "../i18n";
import { forwardRef, useMemo, useState } from "react";
import { Copy, Check, QrCode, Settings, Plus, ShieldCheck, Radio, Users, Search, Wifi, WifiOff, ScanLine, UserPlus, X, Clock } from "lucide-react";
import { canScan, scanPeerId } from "../scan";
import { AppState, Identity, PeerView, shortId, peerLabel, api, errText, isMobile } from "../api";
import { Avatar, IconButton, StatusDot, useToast } from "./ui";

const stateLabel: Record<string, string> = {
  connected: tr("встреча идёт"),
  connecting: tr("подключение…"),
  incoming: tr("зовёт на встречу"),
  disconnected: "",
};

export const Sidebar = forwardRef<
  HTMLInputElement,
  {
    identity: Identity | null;
    state: AppState;
    selected: string | null;
    onSelect: (id: string) => void;
    onShowQr: () => void;
    onSettings: () => void;
    onCreateRoom: () => void;
    unread: Record<string, number>;
  }
>(function Sidebar({ identity, state, selected, onSelect, onShowQr, onSettings, onCreateRoom, unread }, inputRef) {
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  const [peerInput, setPeerInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [filter, setFilter] = useState("");

  const copy = async () => {
    if (!identity) return;
    await navigator.clipboard.writeText(identity.id);
    setCopied(true);
    toast("ok", tr("ID скопирован — отправьте его тому, кого хотите добавить"));
    setTimeout(() => setCopied(false), 1500);
  };

  const scan = async () => {
    try {
      const id = await scanPeerId();
      if (id) await submit(id);
    } catch (e) {
      toast("error", errText(e));
    }
  };

  /** The "+" sends a friend request; nobody is connected until both are in favourites. */
  const submit = async (scanned?: string) => {
    const id = (scanned ?? peerInput).trim().toLowerCase();
    if (!id) return;
    setBusy(true);
    try {
      await api.friendRequest(id);
      setPeerInput("");
      toast("info", tr("Заявка в избранное отправлена — ждём ответа"));
    } catch (e) {
      toast("error", errText(e));
    } finally {
      setBusy(false);
    }
  };

  const f = filter.trim().toLowerCase();
  const match = (p: PeerView) => !f || p.name.toLowerCase().includes(f) || p.id.startsWith(f);
  const favorites = useMemo(
    () => state.peers.filter((p) => p.favorite && match(p)).sort((a, b) => rank(a) - rank(b) || peerLabel(a).localeCompare(peerLabel(b))),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [state.peers, f],
  );
  const requests = state.peers.filter((p) => !p.favorite && (p.friendRequest || p.friendPending || (p.lastError && p.state === "disconnected")));
  // Older versions kept everyone you ever talked to; they stay reachable here until re-added.
  const others = state.peers.filter((p) => !p.favorite && !requests.includes(p) && match(p));
  const connected = state.peers.filter((p) => p.state === "connected").length;
  const full = state.activePeers >= state.maxPeers;
  const roomCount = state.rooms.length + state.joinedRooms.length;

  return (
    <aside className="flex h-full w-64 shrink-0 flex-col border-r border-line bg-panel max-lg:w-60 max-sm:w-full max-sm:border-r-0">
      {/* Brand + status */}
      <div className="flex h-12 items-center gap-2 px-3">
        <div className="flex h-7 w-7 items-center justify-center rounded-md bg-accent text-white">
          <ShieldCheck size={16} />
        </div>
        <div className="min-w-0 flex-1 leading-tight">
          <div className="text-sm font-semibold">GoGet</div>
          <div className="flex items-center gap-1 text-[11px] text-mute">
            {state.online ? <Wifi size={10} className="text-ok" /> : <WifiOff size={10} className="text-warn" />}
            {state.online ? (state.homeRelay ? `${tr("в сети")} · ${relayHost(state.homeRelay)}` : tr("в сети")) : tr("поиск сети…")}
          </div>
        </div>
        <IconButton label={tr("Настройки")} onClick={onSettings}>
          <Settings size={15} />
        </IconButton>
      </div>

      {/* Identity: one compact row */}
      <div className="mx-2 flex items-center gap-1 rounded-[var(--radius-ctl)] bg-raised py-1 pr-1 pl-2.5">
        <div className="min-w-0 flex-1">
          <div className="text-[10px] font-medium tracking-wide text-mute uppercase">{tr("Мой ID")}</div>
          <div className="selectable truncate font-mono text-xs" title={identity?.id}>
            {identity ? shortId(identity.id) : "…"}
          </div>
        </div>
        <IconButton label={tr("Скопировать полный ID")} onClick={copy} disabled={!identity}>
          {copied ? <Check size={14} className="text-ok" /> : <Copy size={14} />}
        </IconButton>
        <IconButton label={tr("Показать QR-код")} onClick={onShowQr} disabled={!identity}>
          <QrCode size={14} />
        </IconButton>
      </div>

      {/* Add to favourites */}
      <form
        className="mx-2 mt-2 flex gap-1"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <input
          ref={inputRef}
          autoComplete="off"
          value={peerInput}
          onChange={(e) => setPeerInput(e.target.value)}
          placeholder={isMobile ? tr("ID — заявка в избранное") : tr("ID — заявка в избранное  (Ctrl+K)")}
          spellCheck={false}
          aria-label={tr("ID человека, которому отправить заявку в избранное")}
          className="selectable h-8 min-w-0 flex-1 rounded-[var(--radius-ctl)] border border-line bg-bg px-2.5 font-mono text-xs outline-none transition-colors placeholder:font-sans placeholder:text-mute focus:border-accent max-sm:h-10"
        />
        {canScan && (
          <button
            type="button"
            onClick={scan}
            aria-label={tr("Сканировать QR-код")}
            title={tr("Сканировать QR-код")}
            className="flex h-8 w-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-ctl)] border border-line text-ink transition active:scale-95 max-sm:h-10 max-sm:w-10"
          >
            <ScanLine size={16} />
          </button>
        )}
        <button
          type="submit"
          disabled={busy || !peerInput.trim()}
          aria-label={tr("Отправить заявку в избранное")}
          title={tr("Отправить заявку в избранное")}
          className="flex h-8 w-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-ctl)] bg-accent text-white transition active:scale-95 disabled:opacity-40 max-sm:h-10 max-sm:w-10"
        >
          <UserPlus size={15} className={busy ? "animate-pulse" : ""} />
        </button>
      </form>

      <div className="mt-1 flex-1 overflow-y-auto px-2 pb-2">
        {/* Rooms: none until the user creates the first one */}
        <SectionHeader title={`${tr("Комнаты")}${roomCount ? ` · ${roomCount}` : ""}`}>
          <IconButton label={tr("Создать комнату")} className="h-6 w-6" onClick={onCreateRoom}>
            <Plus size={14} />
          </IconButton>
        </SectionHeader>
        {state.rooms.map((r) => {
          const joined = r.members.filter((m) => m.status === "joined").length;
          const invited = r.members.filter((m) => m.status === "invited").length;
          return (
            <Row key={r.id} active={selected === `room:${r.id}`} onClick={() => onSelect(`room:${r.id}`)}>
              <div className="flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-md bg-raised text-accent-text">
                <Radio size={14} />
              </div>
              <div className="min-w-0 flex-1 leading-tight">
                <div className="truncate font-medium">{r.name}</div>
                <div className="truncate text-[11px] text-mute">
                  {tr("владелец")}{invited ? trf(" · {n} ждут ответа", { n: invited }) : ""}
                </div>
              </div>
              <span className="flex items-center gap-1 rounded bg-raised px-1.5 py-0.5 font-mono text-[11px] text-dim" title={tr("В комнате / слотов")}>
                <Users size={11} />
                {joined}/{r.maxMembers}
              </span>
            </Row>
          );
        })}
        {state.joinedRooms.map((r) => {
          const owner = state.peers.find((p) => p.id === r.owner);
          return (
            <Row key={r.id} active={selected === `joined:${r.id}`} onClick={() => onSelect(`joined:${r.id}`)}>
              <div className="flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-md bg-raised text-dim">
                <Radio size={14} />
              </div>
              <div className="min-w-0 flex-1 leading-tight">
                <div className="truncate font-medium">{r.name}</div>
                <div className="truncate text-[11px] text-mute">{tr("участник · ")}{owner ? peerLabel(owner) : shortId(r.owner)}</div>
              </div>
            </Row>
          );
        })}

        {/* Friend requests both ways */}
        {requests.length > 0 && (
          <>
            <SectionHeader title={`${tr("Заявки")} · ${requests.length}`} />
            {requests.map((p) => (
              <RequestRow key={p.id} p={p} />
            ))}
          </>
        )}

        {/* Favourites */}
        <SectionHeader title={`${tr("Избранное")} · ${state.peers.filter((p) => p.favorite).length}`}>
          <span className={`font-mono text-[10px] ${full ? "text-warn" : "text-mute"}`} title={tr("Открытых встреч / максимум")}>
            {connected}/{state.maxPeers}
          </span>
        </SectionHeader>
        {state.peers.length > 8 && (
          <div className="relative mb-1">
            <Search size={12} className="absolute top-1/2 left-2 -translate-y-1/2 text-mute" />
            <input
              autoComplete="off"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={tr("Поиск")}
              aria-label={tr("Поиск в избранном")}
              className="h-7 w-full rounded-[var(--radius-ctl)] border border-line bg-bg pr-2 pl-6 text-xs outline-none focus:border-accent max-sm:h-9"
            />
          </div>
        )}
        {favorites.length === 0 && !f && (
          <div className="px-2 py-4 text-xs leading-relaxed text-mute">
            {tr("Пока пусто. Отправьте свой ID другу или вставьте его ID выше — после взаимного согласия вы окажетесь друг у друга в избранном.")}
          </div>
        )}
        {favorites.map((p) => (
          <PeerRow key={p.id} p={p} active={selected === p.id} onSelect={onSelect} unread={unread[p.id]} />
        ))}

        {others.length > 0 && (
          <>
            <SectionHeader title={`${tr("Другие")} · ${others.length}`} />
            {others.map((p) => (
              <PeerRow key={p.id} p={p} active={selected === p.id} onSelect={onSelect} unread={unread[p.id]} />
            ))}
          </>
        )}
      </div>
    </aside>
  );
});

function SectionHeader({ title, children }: { title: string; children?: React.ReactNode }) {
  return (
    <div className="mt-3 flex h-6 items-center gap-1 px-1 first:mt-2">
      <span className="flex-1 text-[10px] font-medium tracking-wide text-mute uppercase">{title}</span>
      {children}
    </div>
  );
}

function Row({ active, onClick, children }: { active: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      onClick={onClick}
      className={`flex h-10 w-full cursor-pointer items-center gap-2 rounded-[var(--radius-ctl)] px-2 text-left transition-colors max-sm:h-14 ${
        active ? "bg-accent/15" : "hover:bg-hover"
      }`}
    >
      {children}
    </button>
  );
}

function PeerRow({ p, active, onSelect, unread }: { p: PeerView; active: boolean; onSelect: (id: string) => void; unread?: number }) {
  const sub = p.lastError && p.state === "disconnected" ? tr("ошибка подключения") : stateLabel[p.state];
  return (
    <Row active={active} onClick={() => onSelect(p.id)}>
      <div className="relative">
        <Avatar name={p.name} id={p.id} size={26} />
        {p.state !== "disconnected" && (
          <span className="absolute -right-0.5 -bottom-0.5 rounded-full bg-panel p-[2px]">
            <StatusDot state={p.state} />
          </span>
        )}
      </div>
      <div className="min-w-0 flex-1 leading-tight">
        <div className="flex items-center gap-1">
          <span className="truncate font-medium">{peerLabel(p)}</span>
          {p.verified && <ShieldCheck size={12} className="shrink-0 text-ok" />}
        </div>
        {sub && (
          <div className={`truncate text-[11px] ${p.state === "incoming" ? "text-warn" : p.lastError && p.state === "disconnected" ? "text-bad" : "text-mute"}`}>
            {sub}
          </div>
        )}
      </div>
      {!!unread && (
        <span className="min-w-4 rounded-full bg-accent px-1 text-center text-[10px] leading-4 font-semibold text-white">{unread}</span>
      )}
    </Row>
  );
}

/** Incoming request: accept / decline inline. Outgoing: waiting, or why it failed. */
function RequestRow({ p }: { p: PeerView }) {
  const toast = useToast();
  const answer = async (yes: boolean) => {
    try {
      await api.respondFriend(p.id, yes);
      if (yes) toast("ok", trf("{who} теперь в избранном", { who: peerLabel(p) }));
    } catch (e) {
      toast("error", errText(e));
    }
  };
  return (
    <div className="flex min-h-10 items-center gap-2 rounded-[var(--radius-ctl)] px-2 py-1 max-sm:min-h-14">
      <Avatar name={p.name} id={p.id} size={26} />
      <div className="min-w-0 flex-1 leading-tight">
        <div className="truncate font-medium" title={p.id}>
          {peerLabel(p)}
        </div>
        <div className={`truncate text-[11px] ${p.friendRequest ? "text-warn" : p.friendPending ? "text-mute" : "text-bad"}`} title={p.lastError ?? ""}>
          {p.friendRequest ? tr("хочет в избранное") : p.friendPending ? tr("заявка отправлена") : p.lastError}
        </div>
      </div>
      {p.friendRequest ? (
        <>
          <IconButton label={tr("Принять заявку")} className="text-ok" onClick={() => answer(true)}>
            <Check size={15} />
          </IconButton>
          <IconButton label={tr("Отклонить заявку")} onClick={() => answer(false)}>
            <X size={15} />
          </IconButton>
        </>
      ) : p.friendPending ? (
        <Clock size={14} className="mr-1.5 shrink-0 text-mute" />
      ) : (
        <IconButton label={tr("Убрать")} onClick={() => api.forget(p.id)}>
          <X size={14} />
        </IconButton>
      )}
    </div>
  );
}

function rank(p: PeerView) {
  return { incoming: 0, connected: 1, connecting: 2, disconnected: 3 }[p.state] ?? 4;
}

function relayHost(url: string) {
  try {
    return new URL(url).hostname.split(".")[0];
  } catch {
    return url;
  }
}
