import { tr } from "../i18n";
import { useMemo } from "react";
import { AppState, peerLabel } from "../api";
import { Avatar, Checkbox, StatusDot } from "./ui";

/**
 * Choose whom to invite into a room — only people from favourites (mutual, by request).
 * `exclude` hides people who are already in the room; `limit` = free slots.
 */
export function InvitePicker({
  state,
  value,
  onChange,
  exclude = [],
  limit,
}: {
  state: AppState;
  value: string[];
  onChange: (ids: string[]) => void;
  exclude?: string[];
  limit: number;
}) {
  const favorites = useMemo(
    () =>
      state.peers
        .filter((p) => p.favorite && !exclude.includes(p.id))
        .sort((a, b) => Number(b.state === "connected") - Number(a.state === "connected") || peerLabel(a).localeCompare(peerLabel(b))),
    [state.peers, exclude],
  );
  const toggle = (id: string, on: boolean) => onChange(on ? [...new Set([...value, id])] : value.filter((x) => x !== id));
  const full = value.length >= limit;

  return (
    <div>
      <div className="mb-1 flex text-xs font-medium text-dim">
        <span className="flex-1">{tr("Из избранного · выбрано ")}{value.length}</span>
        <span className={full ? "text-warn" : "text-mute"}>{tr("свободно слотов: ")}{Math.max(0, limit - value.length)}</span>
      </div>
      <div className="max-h-64 overflow-y-auto rounded-[var(--radius-ctl)] border border-line">
        {favorites.length === 0 && (
          <div className="px-3 py-3 text-xs leading-relaxed text-mute">
            {tr("В избранном никого")}{exclude.length ? tr(" не осталось") : ""}{tr(". Добавьте людей через поле «ID — заявка в избранное» слева: после взаимного согласия их можно приглашать.")}
          </div>
        )}
        {favorites.map((p) => {
          const on = value.includes(p.id);
          return (
            <label
              key={p.id}
              className={`flex h-9 items-center gap-2 px-2.5 max-sm:h-12 ${!on && full ? "opacity-50" : "cursor-pointer hover:bg-hover"}`}
            >
              <Checkbox checked={on} onChange={(v) => (!v || !full) && toggle(p.id, v)} label={peerLabel(p)} />
              <Avatar name={p.name} id={p.id} size={22} />
              <span className="min-w-0 flex-1 truncate">{peerLabel(p)}</span>
              {p.state !== "disconnected" && <StatusDot state={p.state} />}
            </label>
          );
        })}
      </div>
    </div>
  );
}
