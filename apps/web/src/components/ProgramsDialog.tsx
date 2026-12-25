import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AppWindow, Download, Package, RefreshCw, Search, Trash2 } from "lucide-react";
import { AppDialog } from "./AppDialog";
import { MaterialButton } from "./MaterialButton";
import "./ProgramsDialog.css";

type Action = "launch" | "install" | "uninstall";
type Program = { name: string; key: string };
type PackageResult = { name: string; id: string };
const modes = { launch: "Запустить", install: "Установить", uninstall: "Удалить" };
const icons = { launch: AppWindow, install: Download, uninstall: Trash2 };
const popular: PackageResult[] = [
  { name: "7-Zip", id: "7zip.7zip" },
  { name: "VLC", id: "VideoLAN.VLC" },
  { name: "Mozilla Firefox", id: "Mozilla.Firefox" },
  { name: "Visual Studio Code", id: "Microsoft.VisualStudioCode" },
  { name: "Telegram Desktop", id: "Telegram.TelegramDesktop" },
  { name: "Git", id: "Git.Git" },
];

export function ProgramsDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [action, setAction] = useState<Action>("launch");
  const [query, setQuery] = useState("");
  const [programs, setPrograms] = useState<Program[]>([]);
  const [packages, setPackages] = useState<PackageResult[] | null>(null);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const loading = useRef(false);
  const local = action === "launch";
  const Icon = icons[action];
  const text = query.trim();
  const matches = (name: string) => name.toLocaleLowerCase().includes(text.toLocaleLowerCase());
  const localRows = programs.filter(p => matches(p.name)).slice(0, 40);
  const suggestions = action === "install" ? popular.filter(p => matches(p.name) || matches(p.id)) : [];
  const exact = /^[a-z0-9][a-z0-9_+-]*(\.[a-z0-9_+-]+)+$/i.test(text);
  const rows = [...(packages ?? suggestions)];
  if (exact && !rows.some(p => p.id === text)) rows.unshift({ id: text, name: "По точному ID" });

  async function run(message: string, operation: () => Promise<string>) {
    if (loading.current) return;
    loading.current = true;
    setBusy(true); setError(""); setStatus(message);
    try { setStatus(await operation()); }
    catch (err) { setError(err instanceof Error ? err.message : String(err)); setStatus(""); }
    finally { loading.current = false; setBusy(false); }
  }

  function load(refresh: boolean) {
    return run("Читаю меню «Пуск»…", async () => {
      setPrograms(await invoke<Program[]>("list_programs", { refresh }));
      return "";
    });
  }

  useEffect(() => {
    if (!open) return;
    if (local) void load(false);
    input.current?.focus();
  }, [open, local]);

  useEffect(() => {
    if (open || busy) return;
    // A previous removal must never become the default action on reopen.
    setAction("launch");
    setQuery("");
    setPackages(null);
    setPrograms([]);
    setStatus("");
    setError("");
  }, [open, busy]);

  function search() {
    if (local || text.length < 2) return;
    void run("Ищу в WinGet…", async () => {
      const result = await invoke<PackageResult[]>("find_packages", { query: text, installed: action === "uninstall" });
      setPackages(result);
      return result.length ? "" : "Пакетов с полным ID не найдено. Уточните название или введите точный ID.";
    });
  }

  function execute(target: string, name: string) {
    void run("Проверьте действие в окне Windows и дождитесь завершения.", async () => {
      const done = await invoke<boolean>("program_action", { action, target });
      if (!done) return "Действие отменено.";
      if (action === "uninstall") setPackages([]);
      return action === "launch" ? `Запущено · ${name}` : `${action === "install" ? "Установлено" : "Удалено"} · ${target}`;
    });
  }

  const field = <div className="spotlight-search-field">
    <Search size={20} aria-hidden="true" />
    <input ref={input} autoFocus aria-label="Название программы или ID пакета" maxLength={128}
      value={query} readOnly={busy} placeholder={local ? "Найти в меню «Пуск»" : "Название или ID пакета WinGet"}
      onChange={event => { setQuery(event.target.value); setPackages(null); setStatus(""); setError(""); }}
      onKeyDown={event => {
        if (event.key !== "Enter" || event.nativeEvent.isComposing || busy || event.repeat) return;
        event.preventDefault();
        if (local && localRows.length === 1) execute(localRows[0].key, localRows[0].name);
        else search();
      }} />
  </div>;
  return <AppDialog open={open} onClose={onClose} title="Программы" headerContent={field}
    size="wide" presentation="spotlight" variant="info" className="programs-dialog">
    <div className="global-search" aria-busy={busy}>
      <div className="spotlight-categories" role="group" aria-label="Действие с программой">
        {(Object.keys(modes) as Action[]).map(mode => {
          const Glyph = icons[mode];
          return <MaterialButton key={mode} materialKey={`programs.${mode}`} appearance="lens" disabled={busy}
            aria-pressed={mode === action} className={mode === action ? "is-active" : undefined}
            onClick={() => { setAction(mode); setPackages(null); setError(""); setStatus(""); input.current?.focus(); }}>
            <Glyph size={16} aria-hidden="true" />{modes[mode]}
          </MaterialButton>;
        })}
      </div>
      <div className="programs-tools">
        <span>{local ? "Локальные приложения" : action === "install" ? "Каталог WinGet" : "Установленные пакеты WinGet"}</span>
        <MaterialButton materialKey="programs.search" appearance="quiet" disabled={busy || (!local && text.length < 2)}
          onClick={() => local ? void load(true) : search()}>
          {local ? <RefreshCw size={14} /> : <Search size={14} />}{local ? "Обновить" : "Найти в WinGet"}
        </MaterialButton>
      </div>
      {(error || status) && <p className={`spotlight-status${error ? " is-warning" : ""}`} role={error ? "alert" : "status"}>{error || status}</p>}
      <div className="spotlight-results-area">
        {local && !busy && !error && !localRows.length && <p className="spotlight-status">Не найдено. Видны локальные программы с прямым ярлыком без параметров.</p>}
        {!local && packages === null && !rows.length && !busy && <p className="spotlight-status">Введите название и нажмите Enter. Запрос будет передан WinGet.</p>}
        <ul aria-label="Программы">
          {(local ? localRows : rows).map(item => {
            const target = "key" in item ? item.key : item.id;
            return <li className="spotlight-result" key={target}>
              <span className="spotlight-result-icon"><Package size={18} aria-hidden="true" /></span>
              <span className="spotlight-result-copy" data-i18n-skip><strong>{item.name}</strong>{"id" in item && <span>{item.id}</span>}</span>
              <MaterialButton materialKey={`programs.run.${action}`} className={action === "uninstall" ? "danger-button" : "secondary"}
                disabled={busy} aria-label={`${modes[action]} ${item.name}`} onClick={() => execute(target, item.name)}>
                <Icon size={15} aria-hidden="true" />{modes[action]}
              </MaterialButton>
            </li>;
          })}
        </ul>
      </div>
    </div>
  </AppDialog>;
}
