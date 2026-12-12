// @vitest-environment jsdom
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { notificationStore, notify } from "../notifications";
import { acknowledgeReminder, getReminders, updateReminder } from "../product-api";
import { DESKTOP_REMINDER_READ } from "../reminder-events";
import { ReminderDelivery } from "./ReminderDelivery";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockResolvedValue(true) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("../desktop", () => ({ isDesktopApp: () => true }));
vi.mock("../product-api", () => ({
  getReminders: vi.fn(),
  acknowledgeReminder: vi.fn().mockResolvedValue({ acknowledged: true }),
  updateReminder: vi.fn(),
}));

afterEach(() => {
  cleanup();
  notify.dismissAll();
  localStorage.clear();
  vi.clearAllMocks();
});

it("dismisses only the app card for the desktop delivery that was read", async () => {
  const items = [
    { id: "1", title: "Ответить на сообщения", delivery_token: "delivery-1" },
    { id: "2", title: "Позвонить", delivery_token: "delivery-2" },
  ].map(item => ({
    ...item, status: "open" as const, due_at: "2026-11-10T12:00:00Z",
    timezone_label: "Europe/Moscow", delivered_at: null,
  }));
  vi.mocked(getReminders).mockResolvedValue({ items });
  let receive: ((payload: string) => void) | undefined;
  const unlisten = vi.fn();
  vi.mocked(listen).mockImplementation(async (name, handler) => {
    expect(name).toBe(DESKTOP_REMINDER_READ);
    receive = payload => handler({ event: name, id: 1, payload });
    return unlisten;
  });

  const view = render(<ReminderDelivery enabled />);
  await waitFor(() => expect(acknowledgeReminder).toHaveBeenCalledTimes(2));
  expect(invoke).toHaveBeenCalledWith("show_reminder_window", {
    title: items[0].title, deliveryToken: items[0].delivery_token,
  });
  const cardIds = () => notificationStore.getSnapshot().map(card => card.id);
  expect(cardIds()).toEqual(expect.arrayContaining(["reminder.delivery-1", "reminder.delivery-2"]));
  act(() => receive!("delivery-1"));
  expect(cardIds()).toEqual(["reminder.delivery-2"]);
  expect(updateReminder).not.toHaveBeenCalled();

  view.unmount();
  await waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("keeps the Iris notification and snoozes for the configured duration with system delivery off", async () => {
  const item = { id: "3", title: "Проверить сборку", delivery_token: "delivery-3", status: "open" as const,
    due_at: "2026-11-10T12:00:00Z", timezone_label: "Europe/Moscow", delivered_at: null };
  vi.mocked(getReminders).mockResolvedValue({ items: [item] });
  vi.mocked(listen).mockResolvedValue(() => undefined);
  vi.mocked(updateReminder).mockResolvedValue(item);
  render(<ReminderDelivery enabled systemNotifications={false} snoozeMinutes={30} />);
  await waitFor(() => expect(acknowledgeReminder).toHaveBeenCalledWith(item));
  expect(invoke).not.toHaveBeenCalled();
  const card = notificationStore.getSnapshot().find(value => value.id === "reminder.delivery-3");
  const snooze = card?.actions?.find(action => action.label === "Через 30 минут");
  expect(snooze).toBeDefined();
  const now = Date.now();
  await act(async () => { snooze!.onClick(); });
  const [, patch] = vi.mocked(updateReminder).mock.calls[0];
  expect(patch.delivery_token).toBe(item.delivery_token);
  expect(new Date(patch.due_at!).getTime() - now).toBeCloseTo(30 * 60_000, -2);
});

it("unsubscribes on disconnect and starts one fresh delivery poll on reconnect", async () => {
  const unsubscribe = vi.fn();
  vi.mocked(listen).mockResolvedValue(unsubscribe);
  vi.mocked(getReminders).mockResolvedValue({ items: [] });
  const view = render(<ReminderDelivery enabled />);
  await waitFor(() => expect(getReminders).toHaveBeenCalledOnce());
  view.rerender(<ReminderDelivery enabled={false} />);
  await waitFor(() => expect(unsubscribe).toHaveBeenCalledOnce());
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(getReminders).toHaveBeenCalledOnce();
  view.rerender(<ReminderDelivery enabled />);
  await waitFor(() => expect(getReminders).toHaveBeenCalledTimes(2));
  expect(listen).toHaveBeenCalledTimes(2);
});
