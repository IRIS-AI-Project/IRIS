import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { ArrowDown, ArrowUp, RotateCcw, Undo2, X } from "lucide-react";
import { MaterialButton as Button } from "../../components/MaterialButton";
import { CustomSelect } from "../../components/CustomSelect";
import { AppSwitch } from "../../components/AppSwitch";
import { Commands } from "./Commands";
import { Wheel } from "./Wheel";
import { builtins, directions, initial, label, reserved, row, setPrimary, type Menu } from "./model";
import "./menu.css";

export function BloomMenu() {
  const [open, setOpen] = useState(false);
  return (
    <div className="bm-launch">
      <p className="settings-card-subtitle">
        Настройте действия Bloom для выделенного текста и добавьте свои команды.
      </p>
      <Button type="button" materialKey="bloom.launch" onClick={() => setOpen(true)}>
        Круговое меню
      </Button>
      {open && createPortal(<MenuDialog close={() => setOpen(false)} />, document.body)}
    </div>
  );
}

type Snapshot = { menu: Menu; slot: number; selected: boolean };
export function MenuDialog({ close }: { close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [menu, setMenu] = useState<Menu>(initial);
  const [status, setStatus] = useState<"loading" | "ready" | "failed" | "saving">("loading");
  const [notice, setNotice] = useState("");
  const [custom, setCustom] = useState(false);
  const [discard, setDiscard] = useState(false);
  const [slot, setSlot] = useState(2);
  const [selected, setSelected] = useState(true);
  const [history, setHistory] = useState<Snapshot[]>([]);
  useEffect(() => {
    let live = true;
    const dialog = ref.current!;
    dialog.showModal();
    invoke<Menu>("get_bloom_menu")
      .then((m) => {
        if (live) {
          setMenu(m);
          setStatus("ready");
        }
      })
      .catch(() => {
        if (live) setStatus("failed");
      });
    return () => {
      live = false;
      dialog.close();
    };
  }, []);
  const items = row(menu, slot, selected);
  const linked = reserved(menu, items[0]);
  const count = items.length - 1 + Number(!!linked);
  const paired = menu.sectors[slot].length === 2;
  const keys = [...menu.custom.map((c) => c.id), ...builtins];
  function edit(update: (copy: Menu, actions: string[]) => void, message = "") {
    const copy = structuredClone(menu);
    update(copy, row(copy, slot, selected));
    setHistory((h) => [...h.slice(-39), { menu, slot, selected }]);
    setMenu(copy);
    setNotice(message);
  }
  function undo() {
    const snapshot = history.at(-1);
    if (!snapshot) return;
    setMenu(snapshot.menu);
    setSlot(snapshot.slot);
    setSelected(snapshot.selected);
    setHistory((h) => h.slice(0, -1));
    setNotice("Изменение отменено");
  }
  async function save() {
    setStatus("saving");
    try {
      await invoke("save_bloom_menu", { menu });
      close();
    } catch (e) {
      setStatus("ready");
      setNotice("Не удалось сохранить меню. " + String(e));
    }
  }
  function leave() {
    if (status === "saving") return;
    if (custom) {
      setCustom(false);
      return;
    }
    if (history.length) setDiscard(true);
    else close();
  }
  function picker(index: number, add = false) {
    return (
      <CustomSelect
        id={"bm-item-" + index}
        value={add ? "" : items[index]}
        onChange={(e) => {
          const id = e.target.value;
          if (!id) return;
          if (index === 0 && reserved(menu, id) && items.length > 4) {
            setNotice(
              "Для связанной команды нужно одно место у края. Сначала уберите один из четырёх пунктов.",
            );
            return;
          }
          edit((_, list) => {
            if (index === 0) setPrimary(list, id);
            else list[index] = id;
          });
        }}
      >
        {add && (
          <option value="" disabled>
            ＋ Добавить действие
          </option>
        )}
        {keys
          .filter(
            (id) => !index || (!reserved(menu, id) && (!items.includes(id) || (!add && items[index] === id))),
          )
          .map((id) => (
            <option key={id} value={id}>
              {id === "voice" ? "Голосовой разговор" : label(menu, id)}
            </option>
          ))}
      </CustomSelect>
    );
  }
  function move(i: number, j: number) {
    edit((_, actions) => {
      [actions[i], actions[j]] = [actions[j], actions[i]];
    });
  }
  function edgeFocus(index: number) {
    const id = linked && index === 0 ? "bm-reserved" : "bm-item-" + (index + (linked ? 0 : 1));
    document.getElementById(id)?.focus();
  }
  return (
    <dialog
      ref={ref}
      className="bm-dialog"
      aria-label="Круговое меню Bloom"
      onCancel={(e) => {
        e.preventDefault();
        if (discard) setDiscard(false);
        else leave();
      }}
    >
      <header>
        <h2>Круговое меню Bloom</h2>
        <div className="bm-actions">
          {status === "ready" && !custom && !discard && (
            <>
              <Button
                type="button"
                materialKey="bloom.custom"
                onClick={() => {
                  setNotice("");
                  setCustom(true);
                }}
              >
                Мои команды
              </Button>
              <Button
                type="button"
                materialKey="bloom.undo"
                appearance="quiet"
                aria-label="Отменить изменение"
                title="Отменить изменение"
                disabled={!history.length}
                onClick={undo}
              >
                <Undo2 size={17} />
              </Button>
              <Button
                type="button"
                materialKey="bloom.reset"
                appearance="quiet"
                title="Сбросить раскладку"
                aria-label="Сбросить раскладку"
                onClick={() =>
                  edit((m) => {
                    m.sectors = structuredClone(initial.sectors);
                    m.instant = false;
                  }, "Исходная раскладка восстановлена. Ваши команды остались в списке.")
                }
              >
                <RotateCcw size={17} />
              </Button>
            </>
          )}
          <Button
            type="button"
            materialKey="bloom.close"
            appearance="quiet"
            aria-label={custom ? "К секторам" : "Закрыть"}
            onClick={leave}
          >
            <X size={18} />
          </Button>
        </div>
      </header>
      {status === "loading" ? (
        <p role="status">Загружаю меню…</p>
      ) : status === "failed" ? (
        <div className="bm-actions">
          <p role="alert">Не удалось прочитать раскладку. Можно открыть стандартную и сохранить её заново.</p>
          <Button
            materialKey="bloom.recover"
            onClick={() => {
              setStatus("ready");
              edit(() => {});
            }}
          >
            Открыть стандартную
          </Button>
        </div>
      ) : discard ? (
        <div className="bm-actions">
          <p>Закрыть без сохранения изменений?</p>
          <Button materialKey="bloom.continue" onClick={() => setDiscard(false)}>
            Продолжить настройку
          </Button>
          <Button materialKey="bloom.discard" tone="danger" onClick={close}>
            Не сохранять
          </Button>
        </div>
      ) : (
        <>
          <fieldset disabled={status === "saving"} className="bm-workspace">
            <div className="bm-stage">
              <div className="bm-toggle" role="group" aria-label="Предпросмотр">
                {["Без выделения", "С выделением"].map((text, i) => (
                  <Button
                    materialKey={"bloom.state." + i}
                    type="button"
                    key={text}
                    appearance={selected === !!i ? "lens" : "quiet"}
                    tone={selected === !!i ? "accent" : "graphite"}
                    aria-pressed={selected === !!i}
                    onClick={() => setSelected(!!i)}
                  >
                    {text}
                  </Button>
                ))}
              </div>
              <Wheel
                menu={menu}
                slot={slot}
                selected={selected}
                choose={(i) => {
                  setSlot(i);
                  setNotice("");
                }}
                focus={edgeFocus}
              />
              <p>
                {custom
                  ? "Назначить команду можно на выбранный сектор."
                  : "Выберите сектор. В центре всегда доступно «Спросить Iris»."}
              </p>
            </div>
            {custom ? (
              <Commands
                menu={menu}
                close={() => setCustom(false)}
                save={(item, assign) => {
                  edit(
                    (m, list) => {
                      const i = m.custom.findIndex((c) => c.id === item.id);
                      if (i < 0) m.custom.push(item);
                      else m.custom[i] = item;
                      if (assign) setPrimary(list, item.id);
                    },
                    assign ? "Команда назначена на выбранный сектор." : "Команда добавлена в список.",
                  );
                  setCustom(false);
                }}
                remove={(id) => {
                  edit((m) => {
                    m.custom = m.custom.filter((c) => c.id !== id);
                  }, "Команда удалена.");
                  setCustom(false);
                }}
              />
            ) : (
              <section className="bm-properties" aria-label="Свойства сектора">
                <div className="bm-line">
                  <h3>{directions[slot]}</h3>
                  <Button
                    appearance="quiet"
                    materialKey="bloom.reset-sector"
                    onClick={() =>
                      edit((m) => {
                        m.sectors[slot] = structuredClone(initial.sectors[slot]);
                      }, "Восстановлены оба состояния сектора.")
                    }
                  >
                    Сбросить сектор
                  </Button>
                </div>
                <AppSwitch
                  label="Менять при выделении текста"
                  checked={paired}
                  onChange={(enabled) =>
                    edit(
                      (m, list) => {
                        m.sectors[slot] = enabled ? [list, [...list]] : [list];
                      },
                      enabled
                        ? "Переключите предпросмотр, чтобы задать второе действие."
                        : "Текущая команда будет доступна в обоих случаях.",
                    )
                  }
                />
                <div className="bm-field">
                  <label htmlFor="bm-item-0">
                    {paired ? (selected ? "Клик с выделением" : "Клик без выделения") : "Основное действие"}
                  </label>
                  {picker(0)}
                </div>
                {items[0] === "fix" && (
                  <AppSwitch
                    label="Заменять сразу"
                    description="У внешнего края можно один раз выбрать другой режим."
                    checked={menu.instant}
                    onChange={(v) =>
                      edit((m) => {
                        m.instant = v;
                      })
                    }
                  />
                )}
                <div className="bm-line">
                  <strong>У внешнего края</strong>
                  <small>{count} из 4</small>
                </div>
                {linked && (
                  <p id="bm-reserved" tabIndex={0}>
                    {label(menu, linked)} · {linked === "mic" ? "во время разговора" : "разовый выбор режима"}
                  </p>
                )}
                {items.slice(1).map((id, j) => (
                  <div className="bm-row" key={id}>
                    {picker(j + 1)}
                    <Button
                      materialKey="bloom.up"
                      appearance="quiet"
                      disabled={j === 0}
                      aria-label={"Выше — " + label(menu, id)}
                      onClick={() => move(j + 1, j)}
                    >
                      <ArrowUp size={16} />
                    </Button>
                    <Button
                      materialKey="bloom.down"
                      appearance="quiet"
                      disabled={j === items.length - 2}
                      aria-label={"Ниже — " + label(menu, id)}
                      onClick={() => move(j + 1, j + 2)}
                    >
                      <ArrowDown size={16} />
                    </Button>
                    <Button
                      materialKey="bloom.remove"
                      appearance="quiet"
                      aria-label={"Убрать " + label(menu, id)}
                      onClick={() =>
                        edit((_, a) => {
                          a.splice(j + 1, 1);
                        })
                      }
                    >
                      <X size={16} />
                    </Button>
                  </div>
                ))}
                {count < 4 && picker(items.length, true)}
                <div className="bm-field">
                  <label htmlFor="bm-swap">Поменять секторы местами</label>
                  <CustomSelect
                    id="bm-swap"
                    value=""
                    onChange={(e) => {
                      const i = directions.indexOf(e.target.value);
                      if (i < 0) return;
                      edit((m) => {
                        [m.sectors[i], m.sectors[slot]] = [m.sectors[slot], m.sectors[i]];
                      }, "Перемещены оба состояния и все внешние действия.");
                      setSlot(i);
                    }}
                  >
                    <option value="" disabled>
                      Выберите направление
                    </option>
                    {directions.map(
                      (d, i) =>
                        i !== slot && (
                          <option key={d} value={d}>
                            {d + " · " + label(menu, row(menu, i, selected)[0])}
                          </option>
                        ),
                    )}
                  </CustomSelect>
                </div>
              </section>
            )}
          </fieldset>
          <footer>
            <p role="status">{notice || "Изменения появятся при следующем открытии круга."}</p>
            <Button
              type="button"
              tone="accent"
              materialKey="bloom.save"
              disabled={custom || !history.length || status === "saving"}
              onClick={() => void save()}
            >
              Сохранить
            </Button>
          </footer>
        </>
      )}
    </dialog>
  );
}
