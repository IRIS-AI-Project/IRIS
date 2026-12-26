import { useState } from "react";
import { MaterialButton as Button } from "../../components/MaterialButton";
import { CustomSelect } from "../../components/CustomSelect";
import { icons } from "./Wheel";
import { usage, validateCommand, type Menu, type Command } from "./model";

const blank: Command = { id: "", name: "", instruction: "", icon: 0 };
interface Props {
  menu: Menu;
  close: () => void;
  save: (item: Command, assign: boolean) => void;
  remove: (id: string) => void;
}

export function Commands({ menu, close, save, remove }: Props) {
  const [item, setItem] = useState(blank);
  const [error, setError] = useState("");
  const used = usage(menu, item.id);
  function change(patch: Partial<Command>) {
    setItem({ ...item, ...patch });
    setError("");
  }
  function submit(assign: boolean) {
    const next = {
      ...item,
      id: item.id || "custom:" + crypto.randomUUID(),
      name: item.name.trim(),
      instruction: item.instruction.trim(),
    };
    const message = validateCommand(menu, next);
    if (message) {
      setError(message);
      return;
    }
    save(next, assign);
  }
  return (
    <section className="bm-properties" aria-label="Свои команды">
      <div className="bm-line">
        <h3>Мои команды</h3>
        <Button materialKey="bloom.back" appearance="quiet" type="button" onClick={close}>
          Назад
        </Button>
      </div>
      <CustomSelect
        id="bm-command"
        value={item.id}
        onChange={(e) => change(menu.custom.find((c) => c.id === e.target.value) ?? blank)}
      >
        <option value="">＋ Новая команда</option>
        {menu.custom.map((c) => (
          <option key={c.id} value={c.id}>
            {c.name}
          </option>
        ))}
      </CustomSelect>
      <label className="bm-field">
        Название в круге
        <input
          value={item.name}
          maxLength={24}
          placeholder="Для чата"
          onChange={(e) => change({ name: e.target.value })}
        />
      </label>
      <div role="group" aria-label="Значок" className="bm-icons">
        {icons.map(([name, Icon], i) => (
          <Button
            type="button"
            key={name}
            materialKey={"bloom.icon." + i}
            appearance={item.icon === i ? "lens" : "quiet"}
            tone={item.icon === i ? "accent" : "graphite"}
            aria-label={name}
            aria-pressed={i === item.icon}
            title={name}
            onClick={() => change({ icon: i })}
          >
            <Icon size={19} />
          </Button>
        ))}
      </div>
      <label className="bm-field">
        Инструкция для Iris
        <textarea
          rows={5}
          value={item.instruction}
          maxLength={12000}
          placeholder="Сократи до двух предложений. Сохрани мой тон, имена и даты."
          onChange={(e) => change({ instruction: e.target.value })}
        />
      </label>
      <p>При запуске Iris получит инструкцию и выбранный текст. Перед заменой вы увидите результат.</p>
      {used.length > 0 && (
        <p>
          Используется в секторах {used.map((v) => v.toLowerCase()).join(", ")}. Для удаления сначала замените
          команду в них.
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="bm-actions">
        {item.id && (
          <Button
            type="button"
            materialKey="bloom.delete"
            tone="danger"
            disabled={!!used.length}
            onClick={() => remove(item.id)}
          >
            Удалить
          </Button>
        )}
        <Button type="button" materialKey="bloom.list" onClick={() => submit(false)}>
          {item.id ? "Обновить" : "В список"}
        </Button>
        <Button type="button" materialKey="bloom.assign" tone="accent" onClick={() => submit(true)}>
          На основной клик
        </Button>
      </div>
    </section>
  );
}
