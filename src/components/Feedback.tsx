import { useState } from "react";
import { CheckCircle2, XCircle, MessageSquare, Paperclip, X, Clock } from "lucide-react";
import { Feedback, TransferView, Verdict, api, errText, isMobile } from "../api";
import { pickFiles } from "../pick";
import { Badge, Button, IconButton, Modal, useToast } from "./ui";

export const verdictInfo: Record<Verdict, { label: string; tone: "ok" | "bad" | "accent"; Icon: typeof CheckCircle2 }> = {
  pass: { label: "Работает", tone: "ok", Icon: CheckCircle2 },
  fail: { label: "Есть проблемы", tone: "bad", Icon: XCircle },
  note: { label: "Заметка", tone: "accent", Icon: MessageSquare },
};

export function VerdictBadge({ verdict }: { verdict: Verdict }) {
  const { label, tone, Icon } = verdictInfo[verdict];
  return (
    <Badge tone={tone}>
      <Icon size={11} /> {label}
    </Badge>
  );
}

/** The answer under a build: what the tester said (outgoing) or what we answered (incoming). */
export function FeedbackLine({ fb, mine }: { fb: Feedback; mine: boolean }) {
  const [open, setOpen] = useState(false);
  const long = fb.text.length > 140 || fb.text.includes("\n");
  return (
    <div className="mt-2 rounded-md border border-line bg-bg/60 px-2.5 py-1.5 text-xs">
      <div className="flex flex-wrap items-center gap-1.5 text-mute">
        <VerdictBadge verdict={fb.verdict} />
        <span>{mine ? "ваш ответ" : "ответ"} · {new Date(fb.ts).toLocaleString("ru-RU", { dateStyle: "short", timeStyle: "short" })}</span>
        {mine && !fb.delivered && (
          <span className="inline-flex items-center gap-1 text-warn" title="Отправитель сейчас не в сети. Ответ уйдёт автоматически при следующем подключении">
            <Clock size={11} /> ждёт отправки
          </span>
        )}
      </div>
      {fb.text && (
        <div className={`selectable mt-1 whitespace-pre-wrap break-words text-ink ${open || !long ? "" : "line-clamp-2"}`}>{fb.text}</div>
      )}
      {long && (
        <button className="mt-0.5 cursor-pointer text-accent-text hover:underline" onClick={() => setOpen(!open)}>
          {open ? "свернуть" : "показать полностью"}
        </button>
      )}
    </div>
  );
}

export function FeedbackModal({ t, onClose }: { t: TransferView; onClose: () => void }) {
  const toast = useToast();
  const [verdict, setVerdict] = useState<Verdict>(t.feedback?.verdict ?? "pass");
  const [text, setText] = useState(t.feedback?.text ?? "");
  const [files, setFiles] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const empty = verdict === "note" && !text.trim() && files.length === 0;

  const submit = async () => {
    setBusy(true);
    try {
      const delivered = await api.sendFeedback(t.id, verdict, text, files);
      toast(
        "ok",
        delivered
          ? files.length
            ? "Ответ отправлен, вложения ждут подтверждения получателя"
            : "Ответ отправлен"
          : "Ответ сохранён и уйдёт, когда отправитель будет в сети",
      );
      onClose();
    } catch (e) {
      toast("error", errText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={`Ответ на «${t.name}»`} onClose={onClose}>
      <div className="space-y-3">
        <div role="radiogroup" aria-label="Результат" className="grid grid-cols-3 gap-1.5">
          {(Object.keys(verdictInfo) as Verdict[]).map((v) => {
            const { label, Icon } = verdictInfo[v];
            const on = verdict === v;
            const tone = v === "pass" ? "border-ok text-ok bg-ok/10" : v === "fail" ? "border-bad text-bad bg-bad/10" : "border-accent text-accent-text bg-accent/10";
            return (
              <button
                key={v}
                type="button"
                role="radio"
                aria-checked={on}
                // mousedown + preventDefault keeps the text field focused: the phone keyboard stays
                // up and the sheet does not jump under the finger.
                onMouseDown={(e) => {
                  e.preventDefault();
                  setVerdict(v);
                }}
                onClick={() => setVerdict(v)}
                className={`flex h-14 cursor-pointer flex-col items-center justify-center gap-1 rounded-[var(--radius-ctl)] border text-xs font-medium transition ${
                  on ? tone : "border-line text-dim hover:bg-hover"
                }`}
              >
                <Icon size={16} />
                {label}
              </button>
            );
          })}
        </div>
        <textarea
          autoFocus={!isMobile}
          value={text}
          maxLength={8000}
          onChange={(e) => setText(e.target.value)}
          rows={5}
          placeholder={verdict === "fail" ? "Что не так: шаги, ожидание, результат, устройство…" : "Комментарий (необязательно)"}
          className="selectable w-full resize-y rounded-[var(--radius-ctl)] border border-line bg-bg px-2.5 py-2 text-[13px] outline-none focus:border-accent"
        />
        <div>
          <div className="flex items-center gap-2">
            <Button size="sm" variant="subtle" onClick={() => pickFiles().then((f) => setFiles([...new Set([...files, ...f])]))}>
              <Paperclip size={13} /> Приложить логи, скриншоты
            </Button>
            <span className="text-[11px] text-mute">{text.length}/8000</span>
          </div>
          {files.length > 0 && (
            <ul className="mt-1.5 space-y-0.5">
              {files.map((f) => (
                <li key={f} className="flex items-center gap-1 text-xs text-dim">
                  <span className="min-w-0 flex-1 truncate" title={f}>
                    {f.split(/[\\/]/).pop()}
                  </span>
                  <IconButton label="Убрать" onClick={() => setFiles(files.filter((x) => x !== f))}>
                    <X size={12} />
                  </IconButton>
                </li>
              ))}
            </ul>
          )}
          {files.length > 0 && (
            <div className="mt-1 text-[11px] text-mute">Вложения уйдут отдельной передачей — отправитель должен быть в сети.</div>
          )}
        </div>
        <div className="flex justify-end gap-2 pt-1">
          <Button onClick={onClose}>Отмена</Button>
          <Button variant="primary" loading={busy} disabled={empty} onMouseDown={(e) => e.preventDefault()} onClick={submit}>
            {t.feedback ? "Обновить ответ" : "Отправить ответ"}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
