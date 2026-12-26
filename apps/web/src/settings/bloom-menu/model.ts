import actions from "./actions.json";
import defaults from "./defaults.json";

export interface Command {
  id: string;
  name: string;
  instruction: string;
  icon: number;
}
export interface Menu {
  version: number;
  instant: boolean;
  custom: Command[];
  sectors: string[][][];
}
export const initial: Menu = defaults;
export const names: Record<string, string> = {
  ...actions,
  voice: "Начать разговор",
  mic: "Микрофон и звук",
  direct: "Заменить сразу",
  preview: "Предпросмотр",
};
export const directions = ["Сверху", "Справа сверху", "Справа снизу", "Снизу", "Слева снизу", "Слева сверху"];
export const builtins = Object.keys(actions);
export function label(menu: Menu, id: string) {
  return menu.custom.find((c) => c.id === id)?.name ?? names[id] ?? "Команда";
}
export function row(menu: Menu, position: number, selected: boolean) {
  const variants = menu.sectors[position];
  return variants[Number(selected)] ?? variants[0];
}
export function reserved(menu: Menu, primary: string) {
  if (primary === "fix") return menu.instant ? "preview" : "direct";
  return primary === "voice" ? "mic" : null;
}
export function setPrimary(items: string[], id: string) {
  const index = items.indexOf(id);
  if (index > 0) {
    if (["voice", "fix"].includes(items[0])) items.splice(index, 1);
    else items[index] = items[0];
  }
  items[0] = id;
}
export function usage(menu: Menu, id: string) {
  return directions.filter((_, index) => menu.sectors[index].some((items) => items.includes(id)));
}
export function validateCommand(menu: Menu, command: Command) {
  const name = command.name.trim().toLowerCase();
  if (!name || [...name].length > 24 || !command.instruction.trim() || command.instruction.length > 12000)
    return "Введите название до 24 символов и инструкцию до 12 000 символов.";
  if (
    Object.values(names)
      .concat("Разговор", "Завершить", "Спросить Iris")
      .some((n) => n.toLowerCase() === name) ||
    menu.custom.some((c) => c.id !== command.id && c.name.toLowerCase() === name)
  )
    return "Команда с таким названием уже есть.";
  if (menu.custom.length >= 128 && !menu.custom.some((c) => c.id === command.id))
    return "Можно сохранить до 128 команд.";
  return "";
}
