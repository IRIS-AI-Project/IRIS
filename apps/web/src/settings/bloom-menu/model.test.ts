import { describe, expect, it } from "vitest";
import { initial, label, reserved, row, setPrimary, usage, validateCommand } from "./model";

describe("Bloom menu", () => {
  it("only switches the two right sectors by default", () => {
    const changed = initial.sectors.flatMap((_, i) =>
      row(initial, i, true) !== row(initial, i, false) ? [i] : [],
    );
    expect(changed).toEqual([1, 2]);
    expect(row(initial, 2, true)[0]).toBe("summary");
    expect(row(initial, 2, false)).toEqual(["programs"]);
  });
  it("swaps a fan item with the main click without changing the other context", () => {
    const menu = structuredClone(initial);
    setPrimary(row(menu, 2, true), "reply");
    expect(row(menu, 2, true)).toEqual(["reply", "summary", "explain", "bullets", "tasks"]);
    expect(row(menu, 2, false)).toEqual(["programs"]);
  });
  it("keeps voice and correction out of the editable fan", () => {
    const items = ["fix", "layout", "grammar"];
    setPrimary(items, "grammar");
    expect(items).toEqual(["grammar", "layout"]);
    expect(reserved(initial, "voice")).toBe("mic");
    expect(reserved(initial, "fix")).toBe("direct");
    expect(reserved({ ...initial, instant: true }, "fix")).toBe("preview");
  });
  it("uses a stable command id across renames and reports assigned sectors", () => {
    const menu = structuredClone(initial);
    const command = { id: "custom:1", name: "Для чата", icon: 0, instruction: "Сократи" };
    menu.custom.push(command);
    row(menu, 2, true)[0] = command.id;
    row(menu, 3, false).push(command.id);
    command.name = "Конспект";
    expect(label(menu, row(menu, 2, true)[0])).toBe("Конспект");
    expect(usage(menu, command.id)).toEqual(["Справа снизу", "Снизу"]);
    expect(validateCommand(menu, command)).toBe("");
    expect(validateCommand(menu, { ...command, id: "custom:2" })).toBeTruthy();
    expect(validateCommand(menu, { ...command, name: " сУть " })).toBeTruthy();
    expect(validateCommand(menu, { ...command, instruction: "  " })).toBeTruthy();
  });
});
