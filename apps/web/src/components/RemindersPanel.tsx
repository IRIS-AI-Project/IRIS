import { Disclosure } from "./Disclosure";
import { useCallback, useEffect, useRef, useState } from "react";
import { MaterialButton } from "./MaterialButton";
import {
  IconInterfaceAlertAlarmBell2 as Bell,
} from "../CustomIcons";
import { createReminder, getReminders, updateReminder, type Reminder } from "../product-api";
import { requestJson } from "../api";
import { allowReminderNotifications } from "./ReminderDelivery";
import { isDesktopApp } from "../desktop";
import type { MemoryCommitment } from "../types";
import { interfaceIntlLocale } from "../i18n";
import { REMINDERS_CHANGED } from "../reminder-events";

function localTime(value: string): string {
  const date = new Date(value);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

type ReminderFields = Pick<Reminder, "title" | "due_at">;

function ReminderForm({ item, busy, onSave }: {
  item?: Reminder;
  busy: boolean;
  onSave: (values: ReminderFields) => Promise<boolean>;
}) {
  const savedTitle = item?.title ?? "";
  const savedTime = item ? localTime(item.due_at) : "";
  const [title, setTitle] = useState(savedTitle);
  const [time, setTime] = useState(savedTime);
  useEffect(() => setTitle(savedTitle), [savedTitle]);
  useEffect(() => setTime(savedTime), [savedTime]);
  const due = time === savedTime ? item?.due_at : new Date(time);
  const canSave = Boolean(title.trim() && (title.trim() !== savedTitle || time !== savedTime)
    && (typeof due === "string" || (due && due.getTime() > Date.now())));

  return <form className="reminder-actions reminder-form" onSubmit={async event => {
    event.preventDefault();
    if (busy || !canSave || !due) return;
    const saved = await onSave({ title: title.trim(), due_at: typeof due === "string" ? due : due.toISOString() });
    if (saved && !item) {
      setTitle("");
      setTime("");
    }
  }}>
    <label>Текст напоминания<input required maxLength={500} value={title} disabled={busy}
      onChange={event => setTitle(event.target.value)} /></label>
    <label>Дата и время<input type="datetime-local" required value={time} disabled={busy}
      onChange={event => setTime(event.target.value)} /></label>
    <MaterialButton materialKey={`reminders.save.${item?.id ?? "new"}`} type="submit" className="secondary" disabled={busy || !canSave}>
      {item ? "Сохранить напоминание" : "Создать напоминание"}
    </MaterialButton>
  </form>;
}

export function RemindersPanel({ plans, onChanged, onClearSearch, query = "", sortOrder = "date-desc", remindersEnabled = true }: {
  plans: MemoryCommitment[]; onChanged: () => void; query?: string; remindersEnabled?: boolean;
  onClearSearch?: () => void;
  sortOrder?: "date-desc" | "date-asc" | "alpha-asc" | "alpha-desc";
}) {
  const [reminders, setReminders] = useState<Reminder[]>([]);
  const [filter, setFilter] = useState<"open" | "all">("open");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [creating, setCreating] = useState(false);
  const requestRef = useRef(0);
  const refresh = useCallback(async () => {
    const request = ++requestRef.current;
    try { const response = await getReminders(); if (request === requestRef.current) { setReminders(response.items); setError(""); } }
    catch (cause) { if (request === requestRef.current) setError(cause instanceof Error ? cause.message : "Не удалось загрузить напоминания"); }
  }, []);
  useEffect(() => {
    void refresh();
    if (!remindersEnabled) return () => { requestRef.current++; };
    const timer = window.setInterval(() => void refresh(), 15_000);
    window.addEventListener("focus", refresh);
    window.addEventListener(REMINDERS_CHANGED, refresh);
    return () => {
      requestRef.current++;
      clearInterval(timer);
      window.removeEventListener("focus", refresh);
      window.removeEventListener(REMINDERS_CHANGED, refresh);
    };
  }, [refresh, remindersEnabled]);
  const run = async (action: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await action(); await refresh(); onChanged(); return true; }
    catch (cause) { setError(cause instanceof Error ? cause.message : "Не удалось изменить план"); return false; }
    finally { setBusy(false); }
  };
  const byId = new Map(plans.map(plan => [plan.id, plan as MemoryCommitment & Partial<Reminder>]));
  reminders.forEach(reminder => byId.set(reminder.id, { ...byId.get(reminder.id), ...reminder, kind: byId.get(reminder.id)?.kind || "open_loop", details: byId.get(reminder.id)?.details || "", confidence: 1, importance: 1, user_locked: true }));
  const term = query.trim().toLocaleLowerCase();
  const providedPlanIds = new Set(plans.map(plan => plan.id));
  const terms = (term.match(/[\p{L}\p{N}]+/gu) || []).filter(word => word.length >= 2);
  const items = [...byId.values()].filter(item => (filter === "all" || item.status === "open")
    // Plans have already passed server FTS. Match reminders added by the
    // outbox with the same OR/prefix rule, without discarding server matches.
    && (!terms.length || providedPlanIds.has(item.id) || terms.some(term =>
      (`${item.title} ${item.details || ""}`.toLocaleLowerCase().match(/[\p{L}\p{N}]+/gu) || []).some(word => word.startsWith(term))))).sort((left, right) => {
      if (sortOrder === "alpha-asc") return left.title.localeCompare(right.title);
      if (sortOrder === "alpha-desc") return right.title.localeCompare(left.title);
      const difference = (Date.parse(left.created_at || "") || 0) - (Date.parse(right.created_at || "") || 0);
      return (sortOrder === "date-asc" ? 1 : -1) * (difference || left.id.localeCompare(right.id));
    });
  const patch = (item: typeof items[number], status: "completed" | "cancelled") => run(() => item.delivery_token
    ? updateReminder(item.id, { status, delivery_token: item.delivery_token })
    : requestJson(`/memory/commitments/${encodeURIComponent(item.id)}`, { method: "PATCH", body: JSON.stringify({ status }) }));
  return <section className="reminders-panel" aria-label="Планы и напоминания">
    <div className="reminder-toolbar">
      <Disclosure materialKey="reminders.new" label="Новое напоминание" open={remindersEnabled && creating}
        onOpenChange={setCreating} inert={!remindersEnabled || undefined} className="reminder-create">
        <ReminderForm busy={busy || !remindersEnabled} onSave={async values => {
          const saved = await run(() => createReminder(values));
          if (saved) setCreating(false);
          return saved;
        }} />
      </Disclosure>
      <MaterialButton materialKey="reminders.filter" className="secondary" type="button" aria-pressed={filter === "all"} onClick={() => setFilter(filter === "open" ? "all" : "open")}>{filter === "open" ? "Показать завершённые" : "Скрыть завершённые"}</MaterialButton>
      {reminders.length > 0 && !isDesktopApp() && <MaterialButton materialKey="reminders.permissions" className="secondary" type="button" disabled={!remindersEnabled} title="Разрешить системные уведомления" onClick={() => { void allowReminderNotifications().then(granted => setNotice(granted ? "Системные уведомления разрешены" : "Напоминания будут показаны внутри Iris")).catch(() => setNotice("Напоминания будут показаны внутри Iris")); }}><Bell size={16} aria-hidden="true" />Уведомления</MaterialButton>}
    </div>
    {error && <p role="alert" className="error-text">{error} <MaterialButton materialKey="reminders.retry" className="text-button" type="button" onClick={() => void refresh()}>Повторить</MaterialButton></p>}
    {notice && <p role="status">{notice}</p>}
    {!items.length && <div className="empty-state">
      {term ? <>
        <strong>По запросу ничего не найдено</strong>
        {onClearSearch && <MaterialButton type="button" materialKey="reminders.clear-search" className="secondary" onClick={onClearSearch}>
          Очистить поиск
        </MaterialButton>}
      </> : <>
        <strong>{filter === "open" ? "Предстоящих планов пока нет" : "Планов пока нет"}</strong>
        <span>Попросите Iris запомнить план или напомнить о нём.</span>
      </>}
    </div>}
    <div className="reminders-list">
    {items.map(item => <article className="memory-card reminder-card" id={`memory-record-${item.id}`} key={item.id}>
      <div className="memory-card-main"><div className="memory-card-heading"><h3 data-i18n-skip>{item.title}</h3><span className="memory-status">{{ open: "Предстоит", completed: "Выполнено", cancelled: "Отменено" }[item.status]}</span></div>
        {item.details && <p className="reminder-details" data-i18n-skip>{item.details}</p>}
        {item.due_at && <time dateTime={item.due_at}>{item.delivery_token && <Bell size={14} aria-label="Напоминание" />}{new Date(item.due_at).toLocaleString(interfaceIntlLocale(), { dateStyle: "medium", timeStyle: "short" })}</time>}
        {item.status === "open" && <div className="reminder-card-actions" inert={Boolean(item.delivery_token) && !remindersEnabled || undefined}>
          <MaterialButton materialKey={`reminders.done.${item.id}`} className="secondary" disabled={busy} onClick={() => void patch(item, "completed")}>Готово</MaterialButton>
          <MaterialButton materialKey={`reminders.cancel.${item.id}`} className="text-button" disabled={busy} onClick={() => void patch(item, "cancelled")}>Отменить</MaterialButton>
          {item.delivery_token && <Disclosure materialKey={`reminder.edit.${item.id}`} label="Изменить напоминание" className="reminder-reschedule">
            <ReminderForm item={item as Reminder} busy={busy} onSave={values => run(() => updateReminder(item.id, {
              delivery_token: item.delivery_token,
              ...(values.title !== item.title ? { title: values.title } : {}),
              ...(values.due_at !== item.due_at ? { due_at: values.due_at } : {}),
            }))} />
          </Disclosure>}
        </div>}
      </div>
    </article>)}
    </div>
  </section>;
}
