import { useMemo, useState } from "react";
import { ArrowLeft, FilePlus, FolderPlus, Radio, Send, Users, X, File as FileIcon, Pencil, Trash2, UserPlus, UserMinus, Plug, Share2 } from "lucide-react";
import { AppState, OwnedRoom, JoinedRoom, TransferView, MemberStatus, api, peerLabel, shortId, formatBytes, FINISHED } from "../api";
import { pickFiles, pickFolder, canPickFolder } from "../pick";
import { Avatar, Badge, Button, Checkbox, IconButton, Modal, ProgressBar, StatusDot, useAction } from "./ui";
import { TransferRow, attachmentsOf, plural } from "./TransferRow";
import { verdictInfo } from "./Feedback";
import { InvitePicker } from "./InvitePicker";

const statusText: Record<MemberStatus, string> = { invited: "приглашён", joined: "в комнате", declined: "отклонил" };
const statusTone: Record<MemberStatus, "neutral" | "ok" | "bad"> = { invited: "neutral", joined: "ok", declined: "bad" };

/** Owner view of one room: members, invitations, handing out builds. */
export function RoomPanel({
  state,
  room,
  staged,
  setStaged,
  onBack,
}: {
  state: AppState;
  room: OwnedRoom;
  staged: string[];
  setStaged: (p: string[]) => void;
  onBack?: () => void;
}) {
  const [busy, run] = useAction();
  const [, act] = useAction();
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [inviting, setInviting] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [slots, setSlots] = useState<number | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const peerOf = (id: string) => state.peers.find((p) => p.id === id);
  const nameOf = (id: string) => {
    const p = peerOf(id);
    return p ? peerLabel(p) : shortId(id);
  };
  const joined = room.members.filter((m) => m.status === "joined");
  const online = joined.filter((m) => peerOf(m.id)?.state === "connected");
  const targets = online.filter((m) => picked.has(m.id)).map((m) => m.id);
  const allOn = online.length > 0 && online.every((m) => picked.has(m.id));
  const someOn = online.some((m) => picked.has(m.id));
  const occupied = room.members.filter((m) => m.status !== "declined").length;

  const toggle = (id: string, v: boolean) => {
    const n = new Set(picked);
    if (v) n.add(id);
    else n.delete(id);
    setPicked(n);
  };

  const attach = useMemo(() => attachmentsOf(state.transfers), [state.transfers]);
  const batches = useMemo(
    () => groupBatches(state.transfers.filter((t) => t.outgoing && t.room === room.id)),
    [state.transfers, room.id],
  );

  const send = async () => {
    const ids = await run(
      () => api.sendToMany(targets, staged, room.id),
      targets.length > 1 ? `Сборка предложена ${targets.length} участникам` : "Сборка предложена участнику",
    );
    if (ids) setStaged([]);
  };

  return (
    <div className="flex min-w-0 flex-1 flex-col bg-bg">
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-line bg-panel px-3 max-sm:h-14">
        {onBack && (
          <IconButton label="Назад" onClick={onBack}>
            <ArrowLeft size={16} />
          </IconButton>
        )}
        <div className="flex h-7 w-7 items-center justify-center rounded-md bg-raised text-accent-text">
          <Radio size={15} />
        </div>
        <div className="min-w-0 flex-1 leading-tight">
          <div className="flex items-center gap-1">
            <span className="truncate font-semibold">{room.name}</span>
            <IconButton label="Переименовать комнату" className="h-5 w-5 max-sm:h-8 max-sm:w-8" onClick={() => setRenaming(room.name)}>
              <Pencil size={11} />
            </IconButton>
          </div>
          <div className="text-[11px] text-mute">Вы владелец · сборки участники перераздают друг другу</div>
        </div>
        <button
          className="cursor-pointer"
          title={`В комнате ${joined.length}, приглашено ${occupied - joined.length}, слотов ${room.maxMembers}. Нажмите, чтобы изменить число слотов`}
          onClick={() => setSlots(room.maxMembers)}
        >
          <Badge tone={occupied >= room.maxMembers ? "warn" : "neutral"}>
            <Users size={11} /> {joined.length}/{room.maxMembers}
          </Badge>
        </button>
        <IconButton label="Удалить комнату" onClick={() => setConfirmDelete(true)}>
          <Trash2 size={14} />
        </IconButton>
      </header>

      <div className="flex min-h-0 flex-1 max-lg:flex-col max-lg:overflow-y-auto">
        {/* Members + composer */}
        <section className="flex w-[22rem] shrink-0 flex-col border-r border-line max-lg:w-full max-lg:border-r-0 max-lg:border-b lg:min-h-0">
          <div className="flex items-center gap-2 px-4 pt-3 pb-2">
            <span className="flex-1 text-[10px] font-medium tracking-wide text-mute uppercase">Участники · {room.members.length}</span>
            <Button
              size="sm"
              variant="subtle"
              onClick={() => setInviting(true)}
              disabled={occupied >= room.maxMembers}
              title={occupied >= room.maxMembers ? "Все слоты заняты" : "Пригласить из избранного"}
            >
              <UserPlus size={13} /> Пригласить
            </Button>
          </div>
          <div className="min-h-24 flex-1 overflow-y-auto px-2 max-lg:max-h-80">
            {room.members.length === 0 && (
              <div className="px-2 py-4 text-xs leading-relaxed text-mute">
                <p className="mb-3">
                  В комнате пока никого. Слотов: {room.maxMembers}. Пригласите людей из избранного — они получат приглашение и сами решат,
                  вступать ли.
                </p>
                <Button size="sm" variant="primary" onClick={() => setInviting(true)}>
                  <UserPlus size={13} /> Пригласить из избранного
                </Button>
              </div>
            )}
            {room.members.map((m) => {
              const p = peerOf(m.id);
              const canPick = m.status === "joined" && p?.state === "connected";
              return (
                <div key={m.id} className="group flex h-10 items-center gap-2 rounded-[var(--radius-ctl)] px-2 hover:bg-hover max-sm:h-12">
                  {m.status === "joined" ? (
                    <Checkbox checked={picked.has(m.id)} onChange={(v) => toggle(m.id, v)} label={nameOf(m.id)} />
                  ) : (
                    <span className="w-4 max-sm:w-5" />
                  )}
                  <Avatar name={p?.name ?? ""} id={m.id} size={22} />
                  <span className={`min-w-0 flex-1 truncate ${canPick || m.status !== "joined" ? "" : "text-mute"}`}>{nameOf(m.id)}</span>
                  {p && <StatusDot state={p.state} />}
                  <Badge tone={statusTone[m.status]}>{statusText[m.status]}</Badge>
                  {m.status !== "joined" && p?.state !== "connected" && p?.state !== "connecting" && (
                    <IconButton label="Пригласить снова" className="h-6 w-6" onClick={() => act(() => api.inviteToRoom(room.id, [m.id]), "Приглашение отправлено")}>
                      <Plug size={12} />
                    </IconButton>
                  )}
                  {m.status === "declined" && p?.state === "connected" && (
                    <IconButton label="Пригласить снова" className="h-6 w-6" onClick={() => act(() => api.inviteToRoom(room.id, [m.id]), "Приглашение отправлено")}>
                      <UserPlus size={12} />
                    </IconButton>
                  )}
                  <IconButton
                    label={m.status === "joined" ? "Выгнать из комнаты" : "Убрать из списка"}
                    className="h-6 w-6"
                    onClick={() => act(() => api.kickMember(room.id, m.id))}
                  >
                    <UserMinus size={12} />
                  </IconButton>
                </div>
              );
            })}
          </div>

          <div className="border-t border-line px-4 pt-3 pb-2">
            <div className="mb-2 flex items-center gap-2">
              <span className="flex-1 text-[10px] font-medium tracking-wide text-mute uppercase">
                Выдать сборку · {targets.length} из {online.length} в сети
              </span>
              {online.length > 0 && (
                <label className="flex cursor-pointer items-center gap-1.5 text-xs text-dim">
                  <Checkbox
                    checked={allOn}
                    indeterminate={someOn && !allOn}
                    onChange={(v) => setPicked(v ? new Set(online.map((m) => m.id)) : new Set())}
                    label="Выбрать всех"
                  />
                  всем
                </label>
              )}
            </div>
            {staged.length === 0 ? (
              <div className="flex gap-2">
                <Button variant="subtle" onClick={() => pickFiles().then((p) => p.length && setStaged(p))}>
                  <FilePlus size={14} /> Файлы
                </Button>
                {canPickFolder && (
                  <Button variant="subtle" onClick={() => pickFolder().then((p) => p.length && setStaged(p))}>
                    <FolderPlus size={14} /> Папка
                  </Button>
                )}
              </div>
            ) : (
              <div className="space-y-1">
                {staged.map((p) => (
                  <div key={p} className="flex h-8 items-center gap-2 rounded-[var(--radius-ctl)] bg-raised px-2 text-xs">
                    <FileIcon size={13} className="shrink-0 text-accent-text" />
                    <span className="truncate" title={p}>
                      {baseName(p)}
                    </span>
                    <IconButton label="Убрать" className="ml-auto h-6 w-6" onClick={() => setStaged(staged.filter((x) => x !== p))}>
                      <X size={12} />
                    </IconButton>
                  </div>
                ))}
              </div>
            )}
          </div>
          <div className="p-3 pt-1">
            <Button variant="primary" className="w-full" loading={busy} disabled={!staged.length || !targets.length} onClick={send}>
              <Send size={14} />
              {!staged.length
                ? "Выберите файлы"
                : !targets.length
                  ? "Отметьте участников"
                  : allOn && targets.length > 1
                    ? `Выдать всем (${targets.length})`
                    : `Выдать ${targets.length === 1 ? nameOf(targets[0]) : `${targets.length} участникам`}`}
            </Button>
          </div>
        </section>

        {/* Handed-out builds */}
        <section className="flex min-w-0 flex-1 flex-col lg:min-h-0">
          <div className="flex items-center px-4 pt-3 pb-2">
            <span className="flex-1 text-[10px] font-medium tracking-wide text-mute uppercase">Выданные сборки</span>
            {batches.some((b) => b.items.every((t) => FINISHED.includes(t.state))) && (
              <button className="cursor-pointer text-xs text-mute hover:text-ink" onClick={() => api.clearFinished()}>
                Очистить завершённые
              </button>
            )}
          </div>
          <div className="flex-1 space-y-3 overflow-y-auto px-4 pb-4">
            {batches.length === 0 && <div className="pt-8 text-center text-xs text-mute">В этой комнате сборки ещё не выдавались</div>}
            {batches.map((b) =>
              b.items.length === 1 ? (
                <TransferRow key={b.key} t={b.items[0]} peerName={nameOf(b.items[0].peerId)} attachments={attach.get(b.items[0].id)} />
              ) : (
                <BatchCard key={b.key} items={b.items} peerName={nameOf} attach={attach} />
              ),
            )}
          </div>
        </section>
      </div>

      {inviting && <InviteMembersModal state={state} room={room} onClose={() => setInviting(false)} />}
      {slots !== null && (
        <Modal title="Слоты в комнате" onClose={() => setSlots(null)} width="max-w-sm">
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              const ok = await act(() => api.setRoomSlots(room.id, slots), "Число слотов изменено");
              if (ok !== undefined) setSlots(null);
            }}
          >
            <SlotsField value={slots} onChange={setSlots} min={Math.max(1, occupied)} max={state.maxRoomMembers} />
            <p className="mt-2 mb-3 text-[11px] text-mute">Меньше, чем уже приглашено и вступило ({occupied}), сделать нельзя.</p>
            <div className="flex justify-end">
              <Button variant="primary" type="submit">
                Сохранить
              </Button>
            </div>
          </form>
        </Modal>
      )}
      {renaming !== null && (
        <Modal title="Название комнаты" onClose={() => setRenaming(null)}>
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              const ok = await act(() => api.renameRoom(room.id, renaming));
              if (ok !== undefined) setRenaming(null);
            }}
          >
            <input
              autoFocus
              autoComplete="off"
              value={renaming}
              maxLength={64}
              onChange={(e) => setRenaming(e.target.value)}
              className="selectable mb-3 h-9 w-full rounded-[var(--radius-ctl)] border border-line bg-bg px-3 outline-none focus:border-accent max-sm:h-10"
            />
            <div className="flex justify-end">
              <Button variant="primary" type="submit">
                Сохранить
              </Button>
            </div>
          </form>
        </Modal>
      )}
      {confirmDelete && (
        <Modal title="Удалить комнату?" onClose={() => setConfirmDelete(false)}>
          <p className="mb-4 text-[13px] text-dim">
            Комната «{room.name}» исчезнет у всех участников. Уже скачанные файлы останутся у них на устройствах.
          </p>
          <div className="flex justify-end gap-2">
            <Button onClick={() => setConfirmDelete(false)}>Отмена</Button>
            <Button variant="danger" onClick={() => act(() => api.deleteRoom(room.id), "Комната удалена")}>
              <Trash2 size={13} /> Удалить
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

function InviteMembersModal({ state, room, onClose }: { state: AppState; room: OwnedRoom; onClose: () => void }) {
  const [ids, setIds] = useState<string[]>([]);
  const [busy, run] = useAction();
  const inRoom = room.members.filter((m) => m.status !== "declined").map((m) => m.id);
  return (
    <Modal title={`Пригласить в «${room.name}»`} onClose={onClose}>
      <InvitePicker state={state} value={ids} onChange={setIds} exclude={inRoom} limit={room.maxMembers - inRoom.length} />
      <div className="mt-4 flex justify-end gap-2">
        <Button onClick={onClose}>Отмена</Button>
        <Button
          variant="primary"
          loading={busy}
          disabled={!ids.length}
          onClick={async () => {
            const ok = await run(() => api.inviteToRoom(room.id, ids), "Приглашения отправлены");
            if (ok !== undefined) onClose();
          }}
        >
          <UserPlus size={14} /> Пригласить {ids.length || ""}
        </Button>
      </div>
    </Modal>
  );
}

/** Number of slots: a slider for quick picks plus an exact number field. */
function SlotsField({ value, onChange, min = 1, max }: { value: number; onChange: (n: number) => void; min?: number; max: number }) {
  const clamp = (n: number) => Math.min(max, Math.max(min, Math.round(n) || min));
  return (
    <div>
      <div className="mb-1 text-xs font-medium text-dim">Максимум участников (слотов)</div>
      <div className="flex items-center gap-3">
        <input
          type="range"
          min={min}
          max={max}
          value={value}
          onChange={(e) => onChange(clamp(Number(e.target.value)))}
          aria-label="Слоты"
          className="h-8 min-w-0 flex-1 cursor-pointer accent-[var(--color-accent)]"
        />
        <input
          type="number"
          inputMode="numeric"
          min={min}
          max={max}
          value={value}
          onChange={(e) => onChange(clamp(Number(e.target.value)))}
          aria-label="Слоты числом"
          className="selectable h-8 w-16 rounded-[var(--radius-ctl)] border border-line bg-bg px-2 text-center font-mono outline-none focus:border-accent max-sm:h-10"
        />
      </div>
    </div>
  );
}

export function CreateRoomModal({ state, onClose, onCreated }: { state: AppState; onClose: () => void; onCreated: (id: string) => void }) {
  const [name, setName] = useState("");
  const [slots, setSlots] = useState(Math.min(10, state.maxRoomMembers));
  const [busy, run] = useAction();
  const create = async () => {
    const id = await run(() => api.createRoom(name, slots), "Комната создана — пригласите людей из избранного");
    if (id) {
      onCreated(id);
      onClose();
    }
  };
  return (
    <Modal title="Новая комната" onClose={onClose}>
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          create();
        }}
      >
        <div>
          <div className="mb-1 text-xs font-medium text-dim">Название</div>
          <input
            autoFocus
            autoComplete="off"
            value={name}
            maxLength={64}
            placeholder="Например: QA сборка 1.4"
            onChange={(e) => setName(e.target.value)}
            className="selectable h-8 w-full rounded-[var(--radius-ctl)] border border-line bg-bg px-2.5 outline-none focus:border-accent max-sm:h-10"
          />
        </div>
        <SlotsField value={slots} onChange={setSlots} max={state.maxRoomMembers} />
        <p className="text-[11px] leading-snug text-mute">
          Приглашать можно только людей из избранного. Сборку, выданную в комнате, участники перераздают друг другу — вам не
          придётся отдавать её каждому целиком.
        </p>
        <div className="flex justify-end gap-2 pt-1">
          <Button type="button" onClick={onClose}>
            Отмена
          </Button>
          <Button variant="primary" type="submit" loading={busy} disabled={!name.trim()}>
            Создать
          </Button>
        </div>
      </form>
    </Modal>
  );
}

/** Member view of a room someone else owns: what was handed out here. */
export function JoinedRoomPanel({ state, room, onBack }: { state: AppState; room: JoinedRoom; onBack?: () => void }) {
  const [, act] = useAction();
  const owner = state.peers.find((p) => p.id === room.owner);
  const received = state.transfers.filter((t) => !t.outgoing && !t.replyTo && t.room === room.id).sort((a, b) => b.createdAt - a.createdAt);
  const attach = attachmentsOf(state.transfers);
  return (
    <div className="flex min-w-0 flex-1 flex-col bg-bg">
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-line bg-panel px-3 max-sm:h-14">
        {onBack && (
          <IconButton label="Назад" onClick={onBack}>
            <ArrowLeft size={16} />
          </IconButton>
        )}
        <div className="flex h-7 w-7 items-center justify-center rounded-md bg-raised text-accent-text">
          <Radio size={15} />
        </div>
        <div className="min-w-0 flex-1 leading-tight">
          <div className="truncate font-semibold">{room.name}</div>
          <div className="flex items-center gap-1 text-[11px] text-mute">
            {owner && <StatusDot state={owner.state} />}
            владелец: {owner ? peerLabel(owner) : shortId(room.owner)}
          </div>
        </div>
        <Badge>
          <Users size={11} /> {room.members}
        </Badge>
        {owner?.state === "disconnected" && (
          <Button size="sm" variant="primary" onClick={() => act(() => api.connect(room.owner))}>
            <Plug size={13} /> <span className="max-sm:hidden">Подключиться</span>
          </Button>
        )}
      </header>
      <div className="flex-1 space-y-1.5 overflow-y-auto px-4 py-3">
        {received.length === 0 && (
          <div className="pt-10 text-center text-xs text-mute">Владелец ещё не выдал сборок в этой комнате</div>
        )}
        {received.length > 0 && (
          <div className="pb-1 text-[11px] text-mute">Проверьте сборку и нажмите «Ответить» — владелец увидит результат у себя.</div>
        )}
        {received.map((t) => (
          <TransferRow key={t.id} t={t} attachments={attach.get(t.id)} />
        ))}
      </div>
    </div>
  );
}

function BatchCard({ items, peerName, attach }: { items: TransferView[]; peerName: (id: string) => string; attach: Map<string, TransferView[]> }) {
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState<"all" | "fail" | "pass" | "none">("all");
  const count = (v: string) => items.filter((t) => t.feedback?.verdict === v).length;
  const pass = count("pass");
  const fail = count("fail");
  const notes = count("note");
  const silent = items.filter((t) => t.state === "done" && !t.feedback).length;
  const waitingFiles = items.reduce((n, t) => n + (attach.get(t.id) ?? []).filter((a) => a.state === "incoming").length, 0);
  // Problems first: that is what the owner has to act on.
  const rank = (t: TransferView) => (t.feedback?.verdict === "fail" ? 0 : t.feedback?.verdict === "note" ? 1 : !t.feedback ? 2 : 3);
  const shown = items
    .filter((t) => filter === "all" || (filter === "none" ? t.state === "done" && !t.feedback : t.feedback?.verdict === filter))
    .sort((a, b) => rank(a) - rank(b));
  const done = items.filter((t) => t.state === "done").length;
  const failed = items.filter((t) => ["failed", "declined", "cancelled"].includes(t.state)).length;
  const total = items.reduce((s, t) => s + t.total, 0);
  const sent = items.reduce((s, t) => s + t.transferred, 0);
  const first = items[0];
  const swarm = items.some((t) => t.swarmLinks !== null);
  return (
    <div className="rounded-[var(--radius-card)] border border-line bg-panel animate-in">
      <button onClick={() => setOpen(!open)} className="flex w-full cursor-pointer items-center gap-2.5 px-3 py-2 text-left">
        <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-accent/12 text-accent-text">
          <Radio size={14} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium">{first.name}</div>
          <div className="flex flex-wrap items-center gap-1.5 text-xs text-mute">
            <span>
              {formatBytes(first.total)} × {items.length}
            </span>
            <Badge tone={done === items.length ? "ok" : "neutral"}>
              {done}/{items.length} получили
            </Badge>
            {failed > 0 && <Badge tone="bad">{failed} не получили</Badge>}
            {pass > 0 && <Badge tone="ok">✓ {pass}</Badge>}
            {fail > 0 && <Badge tone="bad">✗ {fail}</Badge>}
            {notes > 0 && <Badge tone="accent">💬 {notes}</Badge>}
            {silent > 0 && <span title="Получили, но ещё не ответили">{plural(silent, "без ответа", "без ответа", "без ответа")}</span>}
            {waitingFiles > 0 && <Badge tone="warn">{plural(waitingFiles, "вложение ждёт", "вложения ждут", "вложений ждут")}</Badge>}
            {swarm && (
              <span title="Участники получают куски сборки и друг от друга; первым в очереди достаётся больше вашей скорости">
                <Badge tone="accent">
                  <Share2 size={10} /> рой
                </Badge>
              </span>
            )}
          </div>
        </div>
        <span className="text-xs text-accent-text">{open ? "свернуть" : "по людям"}</span>
      </button>
      <div className="px-3 pb-2">
        <ProgressBar value={total ? (sent / total) * 100 : 0} tone={done === items.length ? "ok" : "accent"} />
      </div>
      {open && (
        <div className="space-y-1.5 border-t border-line p-2">
          {pass + fail + notes > 0 && (
            <div className="flex flex-wrap gap-1 pb-1" role="tablist" aria-label="Фильтр по ответам">
              {(
                [
                  ["all", `Все · ${items.length}`],
                  ["fail", `${verdictInfo.fail.label} · ${fail}`],
                  ["pass", `${verdictInfo.pass.label} · ${pass}`],
                  ["none", `Без ответа · ${silent}`],
                ] as const
              ).map(([k, label]) => (
                <button
                  key={k}
                  role="tab"
                  aria-selected={filter === k}
                  onClick={() => setFilter(k)}
                  className={`h-6 cursor-pointer rounded px-2 text-[11px] ${filter === k ? "bg-accent/15 text-accent-text" : "text-mute hover:bg-hover"}`}
                >
                  {label}
                </button>
              ))}
            </div>
          )}
          {shown.map((t) => (
            <TransferRow key={t.id} t={t} peerName={peerName(t.peerId)} attachments={attach.get(t.id)} />
          ))}
        </div>
      )}
    </div>
  );
}

function groupBatches(ts: TransferView[]) {
  const map = new Map<string, TransferView[]>();
  for (const t of ts) {
    const k = t.batch ?? t.id;
    map.set(k, [...(map.get(k) ?? []), t]);
  }
  return [...map.entries()]
    .map(([key, items]) => ({ key, items: items.sort((a, b) => a.peerId.localeCompare(b.peerId)), at: Math.max(...items.map((i) => i.createdAt)) }))
    .sort((a, b) => b.at - a.at);
}

function baseName(p: string) {
  const s = decodeURIComponent(p).split(/[\\/]/).filter(Boolean);
  return s[s.length - 1] ?? p;
}
