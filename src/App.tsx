import { tr, trf, lang, setLang, type Lang } from "./i18n";
import { getTheme, setTheme, type Theme } from "./theme";
import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { Lock, UserPlus, FolderOpen, Copy, UploadCloud, Radio, Handshake } from "lucide-react";
import { AppState, Identity, Settings, UpdateInfo, PeerView, RoomInvite, api, shortId, formatBytes, peerLabel, isMobile, errText } from "./api";
import { Sidebar } from "./components/Sidebar";
import { PeerPanel, unreadCount } from "./components/PeerPanel";
import { RoomPanel, JoinedRoomPanel, CreateRoomModal, revealSaved } from "./components/RoomPanel";
import { Button, Modal, useAction, useMediaQuery, useToast } from "./components/ui";

const EMPTY: AppState = {
  online: false,
  homeRelay: null,
  maxPeers: 100,
  maxRoomMembers: 100,
  activePeers: 0,
  peers: [],
  transfers: [],
  rooms: [],
  joinedRooms: [],
  invites: [],
};

/** Selection keys: a peer id, `room:<id>` for rooms we own, `joined:<id>` for rooms we are in. */
const isRoomKey = (k: string | null) => !!k && (k.startsWith("room:") || k.startsWith("joined:"));

export default function App() {
  const toast = useToast();
  const narrow = useMediaQuery("(max-width: 639px)");
  const [identity, setIdentity] = useState<Identity | null>(null);
  const [state, setState] = useState<AppState>(EMPTY);
  const [selected, setSelected] = useState<string | null>(null);
  const [tab, setTab] = useState<"files" | "chat">("files");
  const [showQr, setShowQr] = useState(false);
  const [settings, setSettings] = useState(false);
  const [creatingRoom, setCreatingRoom] = useState(false);
  const [staged, setStaged] = useState<string[]>([]);
  const [dragging, setDragging] = useState(false);
  const [fatal, setFatal] = useState<string | null>(null);
  const connectRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api
      .identity()
      .then((id) => {
        setIdentity(id);
        if (id.firstRun) setSettings(true);
      })
      .catch((e) => setFatal(String(e)));
    api.state().then(setState).catch(() => {});
    const un = api.onState(setState);
    return () => {
      un.then((f) => f());
    };
  }, []);

  useNotifications(state, toast);

  // Keep selection valid; on wide screens auto-pick something useful.
  // A just-dialed peer appears in the state a moment later — only drop the selection when a
  // peer we have already seen disappears (e.g. it was forgotten).
  const seenPeers = useRef(new Set<string>());
  useEffect(() => {
    const present =
      state.peers.some((p) => p.id === selected) ||
      state.rooms.some((r) => `room:${r.id}` === selected) ||
      state.joinedRooms.some((r) => `joined:${r.id}` === selected);
    if (selected && present) seenPeers.current.add(selected);
    if (selected && !present && seenPeers.current.has(selected)) {
      // The peer was forgotten, the room deleted or we were removed from it.
      seenPeers.current.delete(selected);
      setSelected(null);
    }
    if (!selected && !narrow) {
      const pick = state.peers.find((p) => p.state === "incoming" || p.state === "connected");
      if (pick) setSelected(pick.id);
    }
  }, [state.peers, state.rooms, state.joinedRooms, selected, narrow]);

  // Phone layout: the system Back button returns from a conversation to the list instead of
  // closing the app (Tauri maps Android Back to WebView history).
  useEffect(() => {
    if (!narrow) return;
    if (selected) history.pushState({ goget: selected }, "");
    const h = () => setSelected(null);
    window.addEventListener("popstate", h);
    return () => window.removeEventListener("popstate", h);
  }, [narrow, selected]);

  // Global shortcuts.
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (narrow) setSelected(null);
        setTimeout(() => connectRef.current?.focus(), 0);
      }
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [narrow]);

  // Window-wide drag & drop (desktop): drop onto a peer sends, drop onto the room stages.
  const selRef = useRef(selected);
  selRef.current = selected;
  const stateRef = useRef(state);
  stateRef.current = state;
  useEffect(() => {
    if (isMobile) return;
    const un = getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      const sel = selRef.current;
      const peer = stateRef.current.peers.find((x) => x.id === sel);
      const ownRoom = !!sel && sel.startsWith("room:");
      const canDrop = ownRoom || peer?.state === "connected";
      if (p.type === "enter" || p.type === "over") setDragging(canDrop);
      else if (p.type === "leave") setDragging(false);
      else if (p.type === "drop") {
        setDragging(false);
        if (!canDrop || !p.paths.length) return;
        if (ownRoom) setStaged(p.paths);
        else if (peer)
          api.send(peer.id, p.paths).then(
            () => toast("ok", trf("Предложение отправлено: {who}", { who: peerLabel(peer) })),
            (err) => toast("error", errText(err)),
          );
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [toast]);

  const peer = state.peers.find((p) => p.id === selected) ?? null;
  const incoming = state.peers.find((p) => p.state === "incoming");
  const invite = state.invites[0];
  const ownRoom = selected?.startsWith("room:") ? state.rooms.find((r) => `room:${r.id}` === selected) : undefined;
  const joinedRoom = selected?.startsWith("joined:") ? state.joinedRooms.find((r) => `joined:${r.id}` === selected) : undefined;
  const unread = Object.fromEntries(
    state.peers.filter((p) => !(p.id === selected && tab === "chat")).map((p) => [p.id, unreadCount(p)]),
  );

  if (fatal) {
    return (
      <div className="flex h-full items-center justify-center p-10 text-center">
        <div>
          <div className="mb-2 text-base font-semibold text-bad">{tr("Не удалось запустить сетевой модуль")}</div>
          <div className="selectable font-mono text-xs text-dim">{fatal}</div>
        </div>
      </div>
    );
  }

  const select = (id: string) => {
    if (id !== selected && isRoomKey(id)) setStaged([]);
    setSelected(id);
    setTab("files");
  };
  const back = narrow ? () => history.back() : undefined;
  const showSidebar = !narrow || !selected;
  const showMain = !narrow || !!selected;

  return (
    <div className="flex h-full">
      <UpdateBanner />
      {showSidebar && (
        <Sidebar
          ref={connectRef}
          identity={identity}
          state={state}
          selected={selected}
          onSelect={select}
          onShowQr={() => setShowQr(true)}
          onSettings={() => setSettings(true)}
          onCreateRoom={() => setCreatingRoom(true)}
          unread={unread}
        />
      )}

      {showMain &&
        (ownRoom ? (
          <RoomPanel key={ownRoom.id} state={state} room={ownRoom} staged={staged} setStaged={setStaged} onBack={back} />
        ) : joinedRoom ? (
          <JoinedRoomPanel key={joinedRoom.id} state={state} room={joinedRoom} onBack={back} />
        ) : peer ? (
          <PeerPanel
            key={peer.id}
            peer={peer}
            rooms={state.rooms}
            transfers={state.transfers.filter((t) => t.peerId === peer.id && !t.room).sort((a, b) => b.createdAt - a.createdAt)}
            onBack={back}
            tab={tab}
            onTab={setTab}
          />
        ) : (
          <Welcome onCreateRoom={() => setCreatingRoom(true)} />
        ))}

      {dragging && (
        <div className="pointer-events-none fixed inset-2 z-40 flex items-center justify-center rounded-xl border-2 border-dashed border-accent bg-accent/10 animate-in">
          <div className="flex items-center gap-2 rounded-lg bg-panel px-4 py-2 text-sm font-medium shadow-xl">
            <UploadCloud size={18} className="text-accent-text" />
            {ownRoom ? trf("Отпустите, чтобы выдать в «{room}»", { room: ownRoom.name }) : trf("Отпустите, чтобы отправить: {who}", { who: peer ? peerLabel(peer) : "" })}
          </div>
        </div>
      )}

      {showQr && identity && <QrModal identity={identity} onClose={() => setShowQr(false)} />}
      {settings && (
        <SettingsModal
          welcome={identity?.firstRun ?? false}
          onClose={() => {
            setSettings(false);
            api.identity().then(setIdentity);
          }}
        />
      )}
      {creatingRoom && <CreateRoomModal state={state} onClose={() => setCreatingRoom(false)} onCreated={(id) => select(`room:${id}`)} />}
      {incoming ? (
        <IncomingModal peer={incoming} onAccepted={() => select(incoming.invite ? `joined:${incoming.invite.room}` : incoming.id)} />
      ) : (
        invite && (
          <InviteModal
            key={invite.roomId}
            invite={invite}
            from={state.peers.find((p) => p.id === invite.from)}
            onJoined={() => select(`joined:${invite.roomId}`)}
          />
        )
      )}
    </div>
  );
}

function InviteModal({ invite, from, onJoined }: { invite: RoomInvite; from?: PeerView; onJoined: () => void }) {
  const [busy, run] = useAction();
  return (
    <Modal title={tr("Приглашение в комнату")} width="max-w-sm">
      <div className="mb-3 flex items-center gap-3">
        <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-accent/15 text-accent-text">
          <Radio size={20} />
        </div>
        <div className="min-w-0">
          <div className="truncate font-semibold">«{invite.name}»</div>
          <div className="truncate text-[12px] text-dim">
            {tr("приглашает ")}{from ? peerLabel(from) : shortId(invite.from)}{tr(" · участников: ")}{invite.members}
          </div>
        </div>
      </div>
      <p className="mb-4 text-[13px] text-dim">
        {tr("В комнате владелец выдаёт сборки, а участники перераздают их друг другу, чтобы всем скачалось быстрее.")}
      </p>
      <div className="flex justify-end gap-2">
        <Button variant="danger" onClick={() => run(() => api.respondInvite(invite.roomId, false))}>
          {tr("Отклонить")}
        </Button>
        <Button
          variant="primary"
          loading={busy}
          onClick={async () => {
            const ok = await run(() => api.respondInvite(invite.roomId, true), trf("Вы в комнате «{room}»", { room: invite.name }));
            if (ok !== undefined) onJoined();
          }}
        >
          {tr("Вступить")}
        </Button>
      </div>
    </Modal>
  );
}

function IncomingModal({ peer, onAccepted }: { peer: PeerView; onAccepted: () => void }) {
  const [busy, run] = useAction();
  const inv = peer.invite;
  const meet = peer.knock === "meet";
  const title = inv ? tr("Приглашение в комнату") : meet ? tr("Заявка на встречу 1P21P") : tr("Запрос на подключение");
  return (
    <Modal title={title} width="max-w-sm">
      <div className="mb-3 flex items-center gap-3">
        <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-accent/15 text-accent-text">
          {meet ? <Handshake size={20} /> : <UserPlus size={20} />}
        </div>
        <div className="min-w-0">
          <div className="font-semibold">{peer.name || tr("Неизвестный узел")}</div>
          <div className="selectable truncate font-mono text-[11px] text-mute" title={peer.id}>
            {peer.id}
          </div>
        </div>
      </div>
      {inv && (
        <div className="mb-3 flex items-center gap-2 rounded-[var(--radius-ctl)] bg-raised px-3 py-2 text-[13px]">
          <Radio size={15} className="shrink-0 text-accent-text" />
          <span className="min-w-0 truncate">
            {tr("приглашает вас в комнату")}<b>«{inv.name}»</b>
          </span>
        </div>
      )}
      <p className="mb-4 text-[13px] text-dim">
        {meet
          ? tr("Человек из вашего избранного зовёт на личную встречу: чат и файлы один на один.")
          : inv
            ? tr("В комнате владелец выдаёт сборки, а участники перераздают их друг другу. Ваше имя видят владелец и участники, с которыми вы обмениваетесь кусками.")
            : tr("Принимайте, только если ждёте этого человека. Сверьте ID с тем, что он вам прислал.")}
      </p>
      <div className="flex justify-end gap-2">
        <Button variant="danger" onClick={() => api.respondConnection(peer.id, false)}>
          {tr("Отклонить")}
        </Button>
        <Button
          variant="primary"
          loading={busy}
          onClick={async () => {
            await run(() => api.respondConnection(peer.id, true));
            onAccepted();
          }}
        >
          {inv ? tr("Вступить") : meet ? tr("Начать встречу") : tr("Принять")}
        </Button>
      </div>
    </Modal>
  );
}

function Welcome({ onCreateRoom }: { onCreateRoom: () => void }) {
  return (
    <div className="flex flex-1 items-center justify-center p-8">
      <div className="max-w-sm">
        <div className="mb-4 flex h-11 w-11 items-center justify-center rounded-xl bg-accent/15 text-accent-text">
          <Lock size={22} />
        </div>
        <h1 className="mb-1.5 text-lg font-semibold">{tr("Защищённая передача сборок")}</h1>
        <p className="mb-5 text-[13px] leading-relaxed text-dim">
          {tr("Файлы идут напрямую между устройствами, шифруются (QUIC + TLS 1.3), подписываются ключом отправителя и сверяются по BLAKE3.")}
        </p>
        <ol className="mb-5 space-y-2 text-[13px]">
          {[
            tr("Отправьте свой ID другу или вставьте его ID в поле слева — ему придёт заявка в избранное."),
            tr("Когда заявку примут, вы окажетесь в избранном друг у друга."),
            tr("Из избранного позовите на встречу 1P21P (чат и файлы один на один) или пригласите в свою комнату."),
            tr("На встрече сверьте 4 эмодзи голосом и перетащите сборку в окно."),
          ].map((s, i) => (
            <li key={i} className="flex gap-2.5">
              <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-raised text-[11px] font-semibold text-accent-text">
                {i + 1}
              </span>
              <span className="text-dim">{s}</span>
            </li>
          ))}
        </ol>
        <div className="mb-5 rounded-[var(--radius-card)] border border-line bg-panel p-3 text-[13px]">
          <div className="mb-1.5 font-medium">{tr("Вас пригласили тестировать?")}</div>
          <ul className="space-y-1 text-dim">
            <li>{tr("1. Отправьте свой ID тому, кто раздаёт сборки (кнопка «Мой ID» или QR).")}</li>
            <li>{tr("2. Примите заявку в избранное и приглашение в комнату.")}</li>
            <li>{tr("3. Сборки придут сами — нажмите «Скачать».")}</li>
            <li>{tr("4. Проверьте и нажмите «Ответить»: работает, есть проблемы или заметка, можно с логами.")}</li>
          </ul>
        </div>
        <p className="mb-3 text-[13px] text-dim">
          <span className="font-medium text-ink">{tr("Раздаёте сборки?")}</span>{" "}
          {tr("Создайте комнату, пригласите людей из избранного и выдавайте сборки — каждому свою или одну всем. Ответы соберутся в карточке раздачи.")}
        </p>
        <Button variant="subtle" onClick={onCreateRoom}>
          <Radio size={14} />{tr(" Создать комнату")}
        </Button>
      </div>
    </div>
  );
}

function QrModal({ identity, onClose }: { identity: Identity; onClose: () => void }) {
  const toast = useToast();
  const [src, setSrc] = useState("");
  useEffect(() => {
    api.idQrSvg().then((svg) => setSrc(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`));
  }, [identity.id]);
  return (
    <Modal title={tr("Мой ID")} onClose={onClose} width="max-w-xs">
      <div className="flex flex-col items-center gap-3">
        {src && <img src={src} alt={tr("QR-код с вашим ID")} className="rounded-lg bg-white p-2" width={240} height={240} />}
        <div className="selectable text-center font-mono text-[11px] break-all text-dim">{identity.id}</div>
        <Button
          size="sm"
          onClick={async () => {
            await navigator.clipboard.writeText(identity.id);
            toast("ok", tr("ID скопирован"));
          }}
        >
          <Copy size={13} />{tr(" Копировать")}
        </Button>
      </div>
    </Modal>
  );
}

function SettingsModal({ onClose, welcome }: { onClose: () => void; welcome: boolean }) {
  const [s, setS] = useState<Settings | null>(null);
  const [theme, setThemeState] = useState<Theme>(getTheme());
  const [busy, run] = useAction();
  useEffect(() => {
    api.settings().then(setS);
  }, []);
  if (!s) return null;
  const save = async () => {
    const ok = await run(() => api.saveSettings(s), tr("Сохранено"));
    if (ok !== undefined) onClose();
  };
  const input =
    "selectable h-8 w-full rounded-[var(--radius-ctl)] border border-line bg-bg px-2.5 outline-none focus:border-accent max-sm:h-10";
  return (
    <Modal title={welcome ? tr("Добро пожаловать в GoGet") : tr("Настройки")} onClose={onClose}>
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        {welcome && (
          <p className="text-[13px] leading-relaxed text-dim">
            {tr("Как вас представить собеседникам? Имя видят только те, с кем вы соединяетесь. Ключ уже создан и сохранён в защищённом хранилище.")}
          </p>
        )}
        {(
          <Field label={tr("Моё имя")} hint={tr("Видно собеседнику при подключении")}>
            <input autoFocus autoComplete="off" value={s.name} maxLength={64} onChange={(e) => setS({ ...s, name: e.target.value })} className={input} />
          </Field>
        )}
        {(
          <>
            <Field
              label={tr("Папка для входящих")}
              hint={isMobile ? tr("Файлы никогда не открываются сами — только по кнопке «Открыть»") : tr("Файлы получают пометку «из интернета» и никогда не открываются сами")}
            >
              <div className="flex gap-1.5">
                <input readOnly value={s.downloadDir} className={`${input} min-w-0 flex-1 text-xs`} />
                {!isMobile && (
                  <Button
                    type="button"
                    onClick={async () => {
                      const r = await open({ directory: true, multiple: false, defaultPath: s.downloadDir });
                      if (typeof r === "string") setS({ ...s, downloadDir: r });
                    }}
                  >
                    <FolderOpen size={14} />
                  </Button>
                )}
              </div>
            </Field>
            <Field
              label={tr("Свои релеи")}
              hint={tr("Пусто — бесплатные публичные релеи iroh. Можно несколько через запятую: если один недоступен, работает другой. Нужен перезапуск. См. docs/RELAY.md")}
            >
              <input
                autoComplete="off"
                value={s.relayUrl}
                placeholder="https://relay.example.com, https://relay2.example.com"
                spellCheck={false}
                onChange={(e) => setS({ ...s, relayUrl: e.target.value })}
                className={`${input} font-mono text-xs`}
              />
            </Field>
            <label className="flex cursor-pointer items-start gap-2.5 rounded-[var(--radius-ctl)] border border-line p-2.5 hover:bg-hover">
              <input
                type="checkbox"
                checked={s.relayOnly || s.stealth}
                disabled={s.stealth}
                onChange={(e) => setS({ ...s, relayOnly: e.target.checked })}
                className="mt-0.5 h-4 w-4 shrink-0 cursor-pointer accent-[var(--color-accent)]"
              />
              <span className="text-xs leading-snug">
                <span className="font-medium text-ink">{tr("Только через релей — скрыть мой IP")}</span>
                <span className="block text-mute">
                  {tr("Собеседники видят адрес релея, а не ваш. Данные по-прежнему шифруются из конца в конец, но скорость ниже, а поиск в локальной сети выключается. Нужен перезапуск.")}
                </span>
              </span>
            </label>
            <label className="flex cursor-pointer items-start gap-2.5 rounded-[var(--radius-ctl)] border border-line p-2.5 hover:bg-hover">
              <input
                type="checkbox"
                checked={s.stealth}
                onChange={(e) => setS({ ...s, stealth: e.target.checked })}
                className="mt-0.5 h-4 w-4 shrink-0 cursor-pointer accent-[var(--color-accent)]"
              />
              <span className="text-xs leading-snug">
                <span className="font-medium text-ink">{tr("Скрытный режим")}</span>
                <span className="block text-mute">
                  {tr("Для сетей с DPI: только релей, без объявлений в локальной сети и без открытых DNS-запросов о собеседниках. Снаружи виден только HTTPS к релею. Лучше вместе с прокси и своим релеем. Нужен перезапуск.")}
                </span>
              </span>
            </label>
            <Field
              label={tr("Прокси")}
              hint={tr("HTTP-прокси для соединения с релеем: Xray, sing-box, v2rayN (HTTP-вход) или Tor (HTTPTunnelPort). SOCKS не поддерживается. Прямые соединения через прокси не идут — включите «Только через релей» или скрытный режим. Нужен перезапуск.")}
            >
              <input
                autoComplete="off"
                value={s.proxyUrl}
                placeholder="http://127.0.0.1:10809"
                spellCheck={false}
                onChange={(e) => setS({ ...s, proxyUrl: e.target.value })}
                className={`${input} font-mono text-xs`}
              />
            </Field>
            <label className={`flex items-start gap-2 ${s.proxyUrl.trim() ? "cursor-pointer" : "opacity-50"}`}>
              <input
                type="checkbox"
                checked={s.updateViaProxy && !!s.proxyUrl.trim()}
                disabled={!s.proxyUrl.trim()}
                onChange={(e) => setS({ ...s, updateViaProxy: e.target.checked })}
                className="mt-0.5 h-4 w-4 shrink-0 cursor-pointer accent-[var(--color-accent)]"
              />
              <span className="text-xs leading-snug">
                <span className="font-medium text-ink">{tr("Использовать настроенный прокси для загрузки обновлений")}</span>
                <span className="block text-mute">{tr("Проверка версии и скачивание установщика пойдут через прокси, а не напрямую к GitHub.")}</span>
              </span>
            </label>
            <div className="grid grid-cols-2 gap-2">
              <Field label={tr("Язык")}>
                <select
                  value={lang}
                  onChange={(e) => setLang(e.target.value as Lang)}
                  className={`${input} cursor-pointer`}
                  aria-label={tr("Язык")}
                >
                  <option value="ru">Русский</option>
                  <option value="en">English</option>
                </select>
              </Field>
              <Field label={tr("Тема")}>
                <select
                  value={theme}
                  onChange={(e) => {
                    const t = e.target.value as Theme;
                    setThemeState(t);
                    setTheme(t);
                  }}
                  className={`${input} cursor-pointer`}
                  aria-label={tr("Тема")}
                >
                  <option value="system">{tr("Как в системе")}</option>
                  <option value="light">{tr("Светлая")}</option>
                  <option value="dark">{tr("Тёмная")}</option>
                </select>
              </Field>
            </div>
            {!welcome && <PrivacyNote />}
            {!welcome && (
              <label className="flex cursor-pointer items-start gap-2">
                <input
                  type="checkbox"
                  checked={s.checkUpdates}
                  onChange={(e) => setS({ ...s, checkUpdates: e.target.checked })}
                  className="mt-0.5 h-4 w-4 shrink-0 cursor-pointer accent-[var(--color-accent)]"
                />
                <span className="text-xs leading-snug">
                  <span className="font-medium text-ink">{tr("Проверять обновления при запуске")}</span>
                  <span className="block text-mute">
                    {tr("Один запрос к GitHub (видит ваш IP). Устанавливаются только файлы с подписью разработчика.")}
                  </span>
                </span>
              </label>
            )}
            {!welcome && (
              <Field label={tr("Адрес обновлений")} hint={tr("Свой файл latest.json. Пусто — релизы GoGet на GitHub.")}>
                <input
                  autoComplete="off"
                  value={s.updateUrl}
                  placeholder="https://example.com/goget/latest.json"
                  spellCheck={false}
                  onChange={(e) => setS({ ...s, updateUrl: e.target.value })}
                  className={`${input} font-mono text-xs`}
                />
              </Field>
            )}
            {!welcome && <AboutBox />}
          </>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <Button type="button" onClick={onClose}>
            {tr("Отмена")}
          </Button>
          <Button variant="primary" type="submit" loading={busy}>
            {tr("Сохранить")}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

/** What GoGet does and does not hide — no promises beyond what the protocol gives. */
function PrivacyNote() {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-[var(--radius-ctl)] border border-line p-2.5 text-xs leading-snug">
      <button type="button" className="flex w-full cursor-pointer items-center justify-between font-medium text-ink" onClick={() => setOpen(!open)}>
        {tr("Что видят другие")}<span className="text-mute">{open ? tr("скрыть") : tr("подробнее")}</span>
      </button>
      {open && (
        <ul className="mt-1.5 list-disc space-y-1 pl-4 text-mute">
          <li>{tr("Содержимое файлов, чат и ответы шифруются из конца в конец (QUIC + TLS 1.3). Релей их прочитать не может.")}</li>
          <li>{tr("Ни регистрации, ни аккаунтов: вы — это ключ на этом устройстве. Имя видят только те, с кем вы соединились.")}</li>
          <li>
            {tr("Собеседник при прямом соединении видит ваш IP-адрес. Включите «Только через релей», чтобы он видел только релей.")}
          </li>
          <li>
            {tr("Релей видит ваш IP и ID ключа (но не данные). Публичный DNS iroh хранит, через какой релей вас искать. Свой релей убирает третью сторону.")}
          </li>
          <li>{tr("В локальной сети GoGet объявляет свой ID через mDNS, чтобы соседи находили вас без интернета.")}</li>
          <li>{tr("GoGet — это не Tor: от провайдера и спецслужб он не прячет сам факт соединения.")}</li>
          <li>{tr("Для сетей с DPI — «Скрытный режим» и прокси: снаружи виден только HTTPS к релею или к прокси. Объём передач всё равно виден.")}</li>
        </ul>
      )}
    </div>
  );
}

/** Install label: desktop replaces itself and restarts; Android opens the system installer. */
const installLabel = (v: string) =>
  isMobile ? trf("Скачать и установить {v}", { v }) : trf("Установить {v} и перезапустить", { v });

/** Startup check (when enabled): a small card with the new version, dismissable. */
function UpdateBanner() {
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [busy, run] = useAction();
  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const s = await api.settings();
        if (!s.checkUpdates || !(await api.updateSource())) return;
        const u = await api.checkUpdate();
        if (alive) setUpdate(u);
      } catch {
        // Offline or no release yet: stay quiet, the manual check in Settings shows errors.
      }
    })();
    return () => {
      alive = false;
    };
  }, []);
  if (!update) return null;
  return (
    <div className="fixed right-3 bottom-3 z-40 w-72 rounded-[var(--radius-card)] border border-line bg-panel p-3 text-xs shadow-lg" role="status">
      <div className="font-medium text-ink">{trf("Доступна версия {v}", { v: update.version })}</div>
      {update.notes && <div className="selectable mt-1 max-h-24 overflow-auto whitespace-pre-wrap text-mute">{update.notes}</div>}
      <div className="mt-2 flex justify-end gap-2">
        <Button type="button" size="sm" variant="ghost" onClick={() => setUpdate(null)}>
          {tr("Позже")}
        </Button>
        <Button type="button" size="sm" variant="primary" loading={busy} onClick={() => run(() => api.installUpdate())}>
          {tr("Обновить")}
        </Button>
      </div>
    </div>
  );
}

function AboutBox() {
  const [version, setVersion] = useState("");
  const [source, setSource] = useState(false);
  const [update, setUpdate] = useState<UpdateInfo | null | undefined>(undefined);
  const [busy, run] = useAction();
  useEffect(() => {
    api.appVersion().then(setVersion).catch(() => {});
    api.updateSource().then(setSource).catch(() => {});
  }, []);
  return (
    <div className="flex flex-wrap items-center gap-2 text-xs text-mute">
      <span>GoGet {version}</span>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        title={tr("Отчёт для разработчика: версии, режим сети, счётчики и журнал. Без ключей, имён и файлов; ID сокращены")}
        onClick={async () => {
          const p = await run(() => api.saveDiagnostics(), tr("Диагностика сохранена в папку загрузок"));
          if (p) await revealSaved(p);
        }}
      >
        {tr("Сохранить диагностику")}
      </Button>
      {source && (
        <>
          {update ? (
            <Button
              type="button"
              size="sm"
              variant="primary"
              loading={busy}
              onClick={() => run(() => api.installUpdate())}
              title={update.notes ?? undefined}
            >
              {installLabel(update.version)}
            </Button>
          ) : (
            <Button
              type="button"
              size="sm"
              loading={busy}
              onClick={async () => {
                const r = await run(() => api.checkUpdate());
                if (r !== undefined) setUpdate(r);
              }}
            >
              {tr("Проверить обновления")}
            </Button>
          )}
          {update === null && <span>{tr("установлена последняя версия")}</span>}
        </>
      )}
    </div>
  );
}

function Field({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return (
    <div>
      <div className="mb-1 text-xs font-medium text-dim">{label}</div>
      {children}
      {hint && <div className="mt-1 text-[11px] leading-snug text-mute">{hint}</div>}
    </div>
  );
}

/** Desktop notifications + in-app toasts for connection requests, offers and finished downloads. */
function useNotifications(state: AppState, toast: (k: "ok" | "error" | "info", t: string) => void) {
  const seen = useRef(new Set<string>());
  const first = useRef(true);
  const allowed = useRef<boolean | null>(null);
  useEffect(() => {
    if (state === EMPTY) return; // wait for the first real snapshot
    (async () => {
      if (allowed.current === null) {
        let ok = await isPermissionGranted();
        if (!ok) ok = (await requestPermission()) === "granted";
        allowed.current = ok;
      }
      const notify = (key: string, title: string, body: string, inApp?: "ok" | "info") => {
        if (seen.current.has(key)) return;
        seen.current.add(key);
        if (first.current) return; // don't replay history on startup
        if (inApp) toast(inApp, `${title}: ${body}`);
        if (allowed.current && !document.hasFocus()) sendNotification({ title, body });
      };
      for (const p of state.peers) {
        if (p.state === "incoming")
          notify(`c:${p.id}:${p.knock}`, p.knock === "meet" ? tr("Заявка на встречу") : p.invite ? tr("Приглашение в комнату") : tr("Запрос на подключение"), p.name || shortId(p.id));
        if (p.friendRequest) notify(`f:${p.id}`, tr("Заявка в избранное"), p.name || shortId(p.id), "info");
        if (p.favorite) notify(`fav:${p.id}`, tr("Теперь в избранном"), p.name || shortId(p.id), "ok");
      }
      for (const t of state.transfers) {
        const from = state.peers.find((p) => p.id === t.peerId);
        if (t.state === "incoming") notify(`t:${t.id}`, trf("{who} отправляет файл", { who: from ? peerLabel(from) : tr("Собеседник") }), `${t.name} · ${formatBytes(t.total)}`, "info");
        if (t.state === "done" && !t.outgoing && !t.replyTo) notify(`d:${t.id}`, tr("Файл получен"), t.name, "ok");
        if (t.outgoing && t.feedback)
          notify(
            `fb:${t.id}:${t.feedback.ts}`,
            `${from ? peerLabel(from) : tr("Тестировщик")}: ${t.feedback.verdict === "pass" ? tr("работает") : t.feedback.verdict === "fail" ? tr("есть проблемы") : tr("ответ")}`,
            `${t.name}${t.feedback.text ? ` — ${t.feedback.text.slice(0, 80)}` : ""}`,
            "info",
          );
      }
      first.current = false;
    })();
  }, [state, toast]);
}
