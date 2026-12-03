import { useState } from "react";
import { File, Folder, ArrowUp, ArrowDown, Check, X, ShieldCheck, ShieldAlert, FolderOpen, Loader2, ExternalLink, MessageSquareReply, Paperclip } from "lucide-react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { TransferView, formatBytes, api, isMobile, FINISHED } from "../api";
import { Badge, Button, IconButton, ProgressBar, useAction } from "./ui";
import { FeedbackLine, FeedbackModal } from "./Feedback";

const stateText: Record<string, string> = {
  preparing: "считаю хеши",
  offered: "ждёт согласия",
  incoming: "хочет отправить вам",
  queued: "в очереди",
  active: "передача",
  verifying: "проверка",
  done: "готово",
  declined: "отклонено",
  cancelled: "отменено",
  failed: "ошибка",
};

export function TransferRow({ t, peerName, attachments = [] }: { t: TransferView; peerName?: string; attachments?: TransferView[] }) {
  const [busy, run] = useAction();
  const [answering, setAnswering] = useState(false);
  const canAnswer = !t.outgoing && t.state === "done" && !t.replyTo;
  const pct = t.total > 0 ? (t.transferred / t.total) * 100 : 0;
  const finished = FINISHED.includes(t.state);
  const live = ["preparing", "queued", "active", "verifying"].includes(t.state);
  const incoming = t.state === "incoming";
  const eta = t.bytesPerSec > 0 ? (t.total - t.transferred) / t.bytesPerSec : null;
  const tone = t.state === "done" ? "ok" : t.state === "failed" ? "bad" : t.state === "incoming" ? "accent" : "neutral";

  return (
    <div
      className={`group rounded-[var(--radius-card)] border px-3 py-2 transition-colors animate-in ${
        incoming ? "border-accent/60 bg-accent/5" : "border-line bg-panel hover:border-hover"
      }`}
    >
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-2">
        <div className={`relative flex h-7 w-7 shrink-0 items-center justify-center rounded-md ${t.outgoing ? "bg-accent/12 text-accent-text" : "bg-ok/12 text-ok"}`}>
          {t.fileCount > 1 ? <Folder size={15} /> : <File size={15} />}
          <span className="absolute -right-1 -bottom-1 rounded-full bg-panel p-px">
            {t.outgoing ? <ArrowUp size={10} className="text-accent-text" /> : <ArrowDown size={10} className="text-ok" />}
          </span>
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            {t.replyTo && (
              <span title="Вложение к ответу на сборку">
                <Paperclip size={12} className="shrink-0 text-mute" />
              </span>
            )}
            <span className="truncate font-medium" title={t.name}>
              {t.name}
            </span>
            {t.signatureOk === true && (
              <span title="Манифест подписан отправителем, хеши проверены">
                <ShieldCheck size={13} className="shrink-0 text-ok" />
              </span>
            )}
            {t.signatureOk === false && (
              <span title="Подпись не совпала — передача отклонена">
                <ShieldAlert size={13} className="shrink-0 text-bad" />
              </span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs whitespace-nowrap text-mute">
            {peerName && <span className="max-w-40 truncate text-dim">{peerName} ·</span>}
            <span>{formatBytes(t.total)}</span>
            {t.fileCount > 1 && <span>· {plural(t.fileCount, "файл", "файла", "файлов")}</span>}
            {!t.outgoing && t.swarmLinks !== null && (
              <span
                title="Сборка из комнаты: куски приходят и от владельца, и от других участников, а вы раздаёте им то, что уже скачали"
                className="text-accent-text"
              >
                · рой: {plural(t.swarmLinks, "участник", "участника", "участников")}
                {t.fromPeers && t.total ? `, от них ${Math.round((t.fromPeers / t.total) * 100)}%` : ""}
              </span>
            )}
            {t.state === "active" ? (
              <span className="font-mono text-dim">
                · {pct.toFixed(0)}% · {formatBytes(t.bytesPerSec)}/с{eta !== null && eta < 360000 ? ` · ${formatEta(eta)}` : ""}
              </span>
            ) : (
              <Badge tone={tone}>
                {live && <Loader2 size={10} className="animate-spin" />}
                {stateText[t.state]}
              </Badge>
            )}
          </div>
        </div>

        <div className={`flex shrink-0 items-center gap-1 ${incoming || canAnswer ? "max-sm:w-full max-sm:justify-end" : ""}`}>
          {canAnswer && (
            <Button size="sm" variant={t.feedback ? "ghost" : "subtle"} onClick={() => setAnswering(true)} title="Отправить результат проверки этой сборки">
              <MessageSquareReply size={13} /> {t.feedback ? "Изменить ответ" : "Ответить"}
            </Button>
          )}
          {incoming && (
            <>
              <Button size="sm" variant="ok" loading={busy} onClick={() => run(() => api.respondOffer(t.id, true))}>
                <Check size={13} /> Скачать
              </Button>
              <IconButton label="Отклонить" onClick={() => run(() => api.respondOffer(t.id, false))}>
                <X size={14} />
              </IconButton>
            </>
          )}
          {(live || t.state === "offered") && (
            <IconButton label="Отменить" onClick={() => api.cancel(t.id)} className="opacity-60 group-hover:opacity-100">
              <X size={14} />
            </IconButton>
          )}
          {t.state === "done" && t.savedPath && (
            isMobile ? (
              <IconButton label="Открыть" onClick={() => run(() => api.openPath(t.savedPath!))}>
                <ExternalLink size={14} />
              </IconButton>
            ) : (
              <IconButton label="Показать в папке" onClick={() => revealItemInDir(t.savedPath!)}>
                <FolderOpen size={14} />
              </IconButton>
            )
          )}
        </div>
      </div>

      {(live || (t.state === "offered" && t.transferred > 0)) && (
        <div className="mt-2">
          <ProgressBar value={t.state === "verifying" ? 100 : pct} />
        </div>
      )}
      {t.error && finished && t.state !== "done" && (
        <div className="mt-1.5 text-xs text-bad">{t.error}</div>
      )}
      {t.feedback && <FeedbackLine fb={t.feedback} mine={!t.outgoing} />}
      {attachments.length > 0 && (
        <div className="mt-2 space-y-1.5 border-l-2 border-line pl-2">
          {attachments.map((a) => (
            <TransferRow key={a.id} t={a} />
          ))}
        </div>
      )}
      {answering && <FeedbackModal t={t} onClose={() => setAnswering(false)} />}
      {incoming && t.manifestHash && (
        <div className="mt-1.5 truncate font-mono text-[11px] text-mute" title={t.manifestHash}>
          BLAKE3 {t.manifestHash.slice(0, 24)}…
        </div>
      )}
    </div>
  );
}

/** Attachments to answers, by the build they answer. */
export function attachmentsOf(all: TransferView[]): Map<string, TransferView[]> {
  const m = new Map<string, TransferView[]>();
  for (const t of all) if (t.replyTo) m.set(t.replyTo, [...(m.get(t.replyTo) ?? []), t]);
  return m;
}

export function plural(n: number, one: string, few: string, many: string) {
  const m10 = n % 10;
  const m100 = n % 100;
  const w = m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
  return `${n} ${w}`;
}

function formatEta(sec: number) {
  if (sec < 60) return `${Math.ceil(sec)} с`;
  if (sec < 3600) return `${Math.floor(sec / 60)} мин`;
  return `${Math.floor(sec / 3600)} ч ${Math.floor((sec % 3600) / 60)} мин`;
}
