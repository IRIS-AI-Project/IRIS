// @vitest-environment jsdom
import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ProgramsDialog, resolveSpokenProgram } from "./ProgramsDialog";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => { cleanup(); invoke.mockReset(); });

it("resolves only a unique exact spoken name and uses the native confirmation", async () => {
  const chrome = { name: "Google Chrome", key: "chrome-key" };
  expect(resolveSpokenProgram("Хром", [chrome])).toEqual(chrome);
  expect(resolveSpokenProgram("Гугл Хром", [chrome])).toEqual(chrome);
  expect(resolveSpokenProgram("браузер", [chrome, { name: "Mozilla Firefox", key: "ff" }])).toBeUndefined();
  expect(resolveSpokenProgram("телеграм", [{ name: "Telegram", key: "tg" }])?.key).toBe("tg");
  expect(resolveSpokenProgram("FileZilla", [
    { name: "FileZilla Client", key: "client" }, { name: "FileZilla Server", key: "server" },
  ])?.key).toBe("client");
  expect(resolveSpokenProgram("Chrome", [chrome, { ...chrome, key: "other" }])).toBeUndefined();
  expect(resolveSpokenProgram("Goog", [chrome])).toBeUndefined();
  invoke.mockResolvedValueOnce([chrome]).mockResolvedValueOnce(false);
  const request = { query: "Хром", revision: 1 };
  const { rerender } = render(<ProgramsDialog open request={request} onClose={vi.fn()} />);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("program_action", { action: "launch", target: "chrome-key" }));
  rerender(<ProgramsDialog open request={request} onClose={vi.fn()} />);
  expect(invoke.mock.calls.filter(([cmd]) => cmd === "program_action")).toHaveLength(1);
});

it("keeps ambiguous spoken requests in the picker", async () => {
  invoke.mockResolvedValue([{ name: "Блокнот", key: "a" }, { name: "Блокнот", key: "b" }]);
  render(<ProgramsDialog open request={{ query: "Блокнот", revision: 1 }} onClose={vi.fn()} />);
  await screen.findAllByRole("button", { name: "Запустить Блокнот" });
  expect(invoke.mock.calls.every(([cmd]) => cmd === "list_programs")).toBe(true);
});

it("launches by opaque key and reports a declined native prompt", async () => {
  invoke.mockResolvedValueOnce([{ name: "Блокнот", key: "opaque-key" }]).mockResolvedValueOnce(false);
  render(<ProgramsDialog open onClose={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Запустить Блокнот" }));
  expect(invoke).toHaveBeenLastCalledWith("program_action", { action: "launch", target: "opaque-key" });
  expect(await screen.findByText("Действие отменено.")).toBeInTheDocument();
});

it("only searches on explicit input and keeps removal separate from search", async () => {
  invoke.mockResolvedValueOnce([]).mockResolvedValueOnce([{ name: "Git", id: "Git.Git" }]).mockResolvedValueOnce(true);
  render(<ProgramsDialog open onClose={vi.fn()} />);
  const remove = screen.getByRole("button", { name: "Удалить" });
  await waitFor(() => expect(remove).toBeEnabled());
  fireEvent.click(remove);
  const input = screen.getByRole("textbox");
  fireEvent.change(input, { target: { value: "Git" } });
  expect(invoke).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(invoke).toHaveBeenLastCalledWith("find_packages", { query: "Git", installed: true });
  fireEvent.click(await screen.findByRole("button", { name: "Удалить Git" }));
  expect(invoke).toHaveBeenLastCalledWith("program_action", { action: "uninstall", target: "Git.Git" });
  expect(await screen.findByText("Удалено · Git.Git")).toBeInTheDocument();
});

it("offers popular packages locally and shows installation errors", async () => {
  invoke.mockResolvedValueOnce([]).mockRejectedValueOnce("WinGet недоступен.");
  render(<ProgramsDialog open onClose={vi.fn()} />);
  const install = screen.getByRole("button", { name: "Установить" });
  await waitFor(() => expect(install).toBeEnabled());
  fireEvent.click(install);
  expect(invoke).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole("button", { name: "Установить VLC" }));
  expect(invoke).toHaveBeenLastCalledWith("program_action", { action: "install", target: "VideoLAN.VLC" });
  expect(await screen.findByRole("alert")).toHaveTextContent("WinGet недоступен.");
});

it("returns to the local launch list after closing the removal tab", async () => {
  invoke.mockResolvedValue([{ name: "Блокнот", key: "key" }]);
  const view = (open: boolean) => <ProgramsDialog open={open} onClose={vi.fn()} />;
  const { rerender } = render(view(true));
  const remove = screen.getByRole("button", { name: "Удалить" });
  await waitFor(() => expect(remove).toBeEnabled());
  fireEvent.click(remove);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "Git.Git" } });
  rerender(view(false));
  rerender(view(true));
  expect(await screen.findByRole("button", { name: "Запустить Блокнот" })).toBeEnabled();
  expect(screen.getByRole("textbox")).toHaveValue("");
  expect(invoke.mock.calls.every(([cmd]) => cmd === "list_programs")).toBe(true);
});
