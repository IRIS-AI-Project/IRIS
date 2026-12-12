// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ApiError } from "../api";
import { SkillsPage } from "./SkillsPage";
import type { SkillsCatalog } from "./api";

const mock = vi.hoisted(() => ({
  desktop: vi.fn(), get: vi.fn(), toggle: vi.fn(), reminders: vi.fn(), search: vi.fn(), patch: vi.fn(), plugin: vi.fn(), emit: vi.fn(), close: vi.fn(), sync: vi.fn(),
}));
vi.mock("../desktop", () => ({ isDesktopApp: mock.desktop }));
vi.mock("@tauri-apps/api/event", () => ({ emit: mock.emit }));
vi.mock("./api", async importOriginal => ({
  ...await importOriginal<typeof import("./api")>(),
  getSkills: mock.get, toggleEditor: mock.toggle, patchEditor: mock.patch, setPluginEnabled: mock.plugin, closeEditor: mock.close,
  toggleReminders: mock.reminders, configureExternalSearch: mock.search, syncEditor: mock.sync,
  EDITOR_SETTING_EVENT: "text-editor-setting",
}));

const catalog: SkillsCatalog = {
  web_search: true,
  external_web_search: { provider: "off", tavily_configured: false },
  reminders: true,
  reminders_installed: true,
  text_editor: { enabled: false, revision: 1, model_available: true },
  plugins: { "coding-agent": { id: "coding-agent", title: "Coding Agent", experimental: true, enabled: false, disabling: false } },
};

function open() {
  const onOpenInternet = vi.fn();
  const onOpenDeepSeek = vi.fn();
  const onOpenCoding = vi.fn();
  const onOpenCodingApi = vi.fn();
  const onCodingAgentStatusChanged = vi.fn();
  render(<SkillsPage active onOpenInternet={onOpenInternet} onOpenDeepSeek={onOpenDeepSeek} onOpenCoding={onOpenCoding}
    onOpenCodingApi={onOpenCodingApi} onCodingAgentStatusChanged={onCodingAgentStatusChanged} />);
  return { onOpenInternet, onOpenDeepSeek, onOpenCoding, onOpenCodingApi };
}

beforeEach(() => {
  vi.resetAllMocks();
  mock.desktop.mockReturnValue(true);
  mock.get.mockResolvedValue(catalog);
  mock.emit.mockResolvedValue(undefined);
  mock.close.mockResolvedValue(undefined);
  mock.plugin.mockReset();
  mock.sync.mockResolvedValue(undefined);
});

test("saves which quick icons appear without toggling the skill", async () => {
  const enabled = { ...catalog.text_editor, enabled: true };
  const updated = { ...enabled, quick_actions: ["fix", "simplify", "translate", "shorten"] };
  mock.get.mockResolvedValue({ ...catalog, text_editor: enabled });
  mock.patch.mockResolvedValue(updated);
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Кнопки у аватара" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Сократить" }));
  await waitFor(() => expect(mock.emit).toHaveBeenCalledWith("text-editor-setting", updated));
  expect(mock.patch).toHaveBeenCalledWith({ quick_actions: updated.quick_actions });
  expect(mock.toggle).not.toHaveBeenCalled();
});

afterEach(cleanup);

test("keeps search settings accessible and can recover from an unavailable catalog", async () => {
  mock.get.mockRejectedValueOnce(new Error("offline"));
  const { onOpenInternet } = open();
  await screen.findByRole("alert");
  expect(screen.queryByRole("button", { name: "Подключить" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Настройки поиска" }));
  expect(onOpenInternet).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: "Повторить" }));
  await screen.findByRole("button", { name: "Подключить" });
});

test("takes the user to the missing key before enabling the editor", async () => {
  mock.get.mockResolvedValue({ ...catalog, text_editor: { ...catalog.text_editor, model_available: false } });
  const { onOpenDeepSeek } = open();
  fireEvent.click(await screen.findByRole("button", { name: "Настроить ключ" }));
  expect(onOpenDeepSeek).toHaveBeenCalledOnce();
  expect(screen.queryByRole("button", { name: "Подключить" })).toBeNull();
  expect(mock.toggle).not.toHaveBeenCalled();
});

test("retries native synchronization without resaving the editor preference", async () => {
  const enabled = { ...catalog.text_editor, enabled: true, revision: 2 };
  const disabled = { ...enabled, enabled: false, revision: 3 };
  mock.toggle.mockResolvedValueOnce(enabled).mockResolvedValueOnce(disabled);
  mock.close.mockRejectedValueOnce(new Error("native IPC"));
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Подключить" }));
  fireEvent.click(await screen.findByRole("button", { name: "Отключить" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Настройка сохранена");
  expect(screen.getByText("Не подключён")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Повторить обновление" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(mock.toggle.mock.calls).toEqual([[true], [false]]);
  expect(mock.emit.mock.calls).toEqual([enabled, disabled, disabled].map(state => ["text-editor-setting", state]));
  expect(mock.close.mock.calls).toEqual([[null], [null]]);
});

test("enables Coding Agent from Skills and opens its existing task view", async () => {
  const enabled = { ...catalog.plugins!["coding-agent"], enabled: true };
  mock.plugin.mockResolvedValue(enabled);
  const { onOpenCoding } = open();

  expect(await screen.findByText("Экспериментальный")).toBeTruthy();
  expect(screen.getByText("Выключен по умолчанию.")).toBeTruthy();
  const enableButton = screen.getByRole("button", { name: "Включить" });
  await waitFor(() => expect(enableButton.hasAttribute("disabled")).toBe(false));
  fireEvent.click(enableButton);
  await waitFor(() => expect(mock.plugin).toHaveBeenCalledWith("coding-agent", true, undefined));
  fireEvent.click(await screen.findByRole("button", { name: "Открыть задачи" }));
  expect(onOpenCoding).toHaveBeenCalledOnce();
});

test.each([
  ["Дождаться завершения", "wait"],
  ["Остановить задачу", "stop"],
] as const)("asks for an explicit %s choice before disabling a running task", async (choice, resolution) => {
  const running = new ApiError(409, { code: "skill_busy", message: "A task is running." });
  const draining = { ...catalog.plugins!["coding-agent"], enabled: true, disabling: true };
  const disabled = { ...catalog.plugins!["coding-agent"], enabled: false, disabling: false };
  const enabledCatalog = { ...catalog, plugins: { "coding-agent": { ...catalog.plugins!["coding-agent"], enabled: true } } };
  mock.plugin.mockRejectedValueOnce(running).mockResolvedValueOnce(draining);
  mock.get.mockResolvedValueOnce(enabledCatalog).mockResolvedValue({
    ...catalog, plugins: { "coding-agent": disabled },
  });
  open();

  fireEvent.click(await screen.findByRole("button", { name: "Отключить" }));
  await screen.findByRole("alertdialog", { name: "Отключить Coding Agent?" });
  fireEvent.click(screen.getByRole("button", { name: choice }));
  await waitFor(() => expect(mock.plugin).toHaveBeenLastCalledWith("coding-agent", false, resolution));
  await waitFor(() => expect(screen.getByText("Выключен по умолчанию.")).toBeTruthy(), { timeout: 3000 });
});

test("keeps the workbench open while disabling and reports an unavailable plugin", async () => {
  const draining = { ...catalog.plugins!["coding-agent"], enabled: true, disabling: true };
  const enabledCatalog = { ...catalog, plugins: { "coding-agent": { ...catalog.plugins!["coding-agent"], enabled: true } } };
  mock.plugin.mockResolvedValueOnce(draining);
  mock.get.mockResolvedValueOnce(enabledCatalog).mockResolvedValue(catalog);
  const { onOpenCoding } = open();
  fireEvent.click(await screen.findByRole("button", { name: "Отключить" }));
  await waitFor(() => expect(mock.plugin).toHaveBeenCalledWith("coding-agent", false, undefined));
  expect(screen.getByRole("button", { name: "Отключается…" }).hasAttribute("disabled")).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Открыть задачи" }));
  expect(onOpenCoding).toHaveBeenCalledOnce();

  cleanup();
  mock.get.mockResolvedValue(catalog);
  mock.plugin.mockRejectedValue(new ApiError(409, { code: "skill_unavailable", message: "Coding Agent is unavailable." }));
  const { onOpenCodingApi } = open();
  const enableButton = await screen.findByRole("button", { name: "Включить" });
  await waitFor(() => expect(enableButton.hasAttribute("disabled")).toBe(false));
  fireEvent.click(enableButton);
  expect((await screen.findByRole("alert")).textContent).toContain("Coding Agent is unavailable.");
  fireEvent.click(screen.getByRole("button", { name: "Настройки API" }));
  expect(onOpenCodingApi).toHaveBeenCalledOnce();
});

test("disconnects and reconnects reminders from their existing card", async () => {
  mock.reminders.mockResolvedValueOnce({ enabled: false }).mockResolvedValueOnce({ enabled: true });
  const onRemindersChanged = vi.fn();
  render(<SkillsPage active onOpenInternet={vi.fn()} onOpenDeepSeek={vi.fn()} onRemindersChanged={onRemindersChanged} />);
  fireEvent.click(await screen.findByRole("button", { name: "Отключить напоминания" }));
  fireEvent.click(await screen.findByRole("button", { name: "Подключить напоминания" }));
  await waitFor(() => expect(onRemindersChanged.mock.calls).toEqual([[false], [true]]));
  expect(mock.reminders.mock.calls).toEqual([[false], [true]]);
  expect(mock.toggle).not.toHaveBeenCalled();
});

test("saves the external provider independently and links to the Tavily key", async () => {
  const onOpenTavily = vi.fn();
  mock.search.mockResolvedValueOnce({ provider: "tavily", tavily_configured: false })
    .mockResolvedValueOnce(catalog.external_web_search);
  render(<SkillsPage active onOpenInternet={vi.fn()} onOpenDeepSeek={vi.fn()} onOpenTavily={onOpenTavily} />);
  const select = await screen.findByLabelText("Источник внешнего поиска");
  fireEvent.click(select);
  fireEvent.click(screen.getByRole("option", { name: "Tavily" }));
  fireEvent.click(await screen.findByRole("button", { name: "Настроить ключ Tavily" }));
  expect(onOpenTavily).toHaveBeenCalledOnce();
  expect(screen.getByText("Включён")).toBeTruthy();
  fireEvent.click(select);
  fireEvent.click(screen.getByRole("option", { name: "Отключён" }));
  await waitFor(() => expect(select.textContent).toBe("Отключён"));
  expect(mock.search.mock.calls).toEqual([["tavily"], ["off"]]);
});

test("filters skills by category and activity and updates when a skill toggles", async () => {
  mock.reminders.mockResolvedValueOnce({ enabled: false });
  open();
  await screen.findByText("Поиск DeepSeek");
  expect(screen.getByTestId("skills-active-count").textContent).toBe("2 из 5");

  fireEvent.click(screen.getByRole("button", { name: "Встроенные" }));
  expect(screen.getByText("Поиск DeepSeek")).toBeTruthy();
  expect(screen.queryByText("Напоминания")).toBeNull();
  expect(screen.queryByText("Редактор текста")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Подключаемые" }));
  expect(screen.queryByText("Поиск DeepSeek")).toBeNull();
  expect(screen.getByText("Напоминания")).toBeTruthy();
  expect(screen.getByText("Редактор текста")).toBeTruthy();
  expect(screen.getByText("Внешний веб-поиск")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: /Активные/ }));
  expect(screen.getByText("Поиск DeepSeek")).toBeTruthy();
  expect(screen.getByText("Напоминания")).toBeTruthy();
  expect(screen.queryByText("Редактор текста")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Отключить напоминания" }));
  await waitFor(() => expect(screen.getByTestId("skills-active-count").textContent).toBe("1 из 5"));
  expect(screen.queryByText("Напоминания")).toBeNull();
});

test("shows an empty state for the active filter when all skills are off and resets back to all", async () => {
  mock.get.mockResolvedValue({
    ...catalog,
    web_search: false,
    reminders: false,
  });
  open();
  await screen.findByText("Поиск DeepSeek");
  expect(screen.getByTestId("skills-active-count").textContent).toBe("0 из 5");

  fireEvent.click(screen.getByRole("button", { name: /Активные/ }));
  expect(screen.getByText("Сейчас нет активных навыков")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Показать все навыки" }));
  expect(screen.getByText("Поиск DeepSeek")).toBeTruthy();
  expect(screen.getByText("Напоминания")).toBeTruthy();
});

test("refreshes the skills catalog from the header button", async () => {
  open();
  await screen.findByText("Поиск DeepSeek");
  expect(mock.get).toHaveBeenCalledTimes(1);

  fireEvent.click(screen.getByRole("button", { name: "Обновить список навыков" }));
  await waitFor(() => expect(mock.get).toHaveBeenCalledTimes(2));
});
