// @vitest-environment jsdom

import "@testing-library/jest-dom/vitest";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import React from "react";
import { IrisSubtitles, splitIntoSubtitleCues, subtitlePlainText } from "./IrisSubtitles";
import type { ChatMessage } from "../types";

afterEach(cleanup);

describe("splitIntoSubtitleCues", () => {
  it("preserves times and punctuation inside long sentences", () => {
    const text = "Встреча назначена на 12:45 возле вокзала, затем мы отправимся домой.";
    const cues = splitIntoSubtitleCues(text, 28);
    expect(cues.join(" ")).toBe(text);
    expect(cues.some(cue => cue.includes("12:45"))).toBe(true);
  });
  it("возвращает пустой массив для пустых строк", () => {
    expect(splitIntoSubtitleCues("")).toEqual([]);
    expect(splitIntoSubtitleCues("   ")).toEqual([]);
  });

  it("возвращает один фрагмент, если текст короткий", () => {
    const text = "Привет! Я Iris.";
    expect(splitIntoSubtitleCues(text, 90)).toEqual(["Привет! Я Iris."]);
  });

  it("разбивает по предложениям при превышении лимита длины", () => {
    const text = "Первое предложение короткое. Второе предложение тоже достаточно короткое. Третье предложение завершает мысль.";
    const cues = splitIntoSubtitleCues(text, 50);
    expect(cues.length).toBeGreaterThan(1);
    expect(cues.every((cue) => cue.length <= 50)).toBe(true);
    expect(cues.join(" ")).toBe(text);
  });

  it("разбивает длинные предложения по знакам препинания и клаузам", () => {
    const longSentence = "Я сегодня хотела рассказать тебе о том, как устроен наш новый модуль памяти, и почему он работает намного быстрее.";
    const cues = splitIntoSubtitleCues(longSentence, 60);
    expect(cues.length).toBeGreaterThan(1);
    expect(cues.every((cue) => cue.length <= 60)).toBe(true);
  });

  it("разбивает по словам при отсутствии знаков препинания", () => {
    const longWordSequence = "слово1 слово2 слово3 слово4 слово5 слово6 слово7 слово8 слово9 слово10";
    const cues = splitIntoSubtitleCues(longWordSequence, 30);
    expect(cues.length).toBeGreaterThan(1);
    expect(cues.every((cue) => cue.length <= 30)).toBe(true);
    expect(cues.join(" ")).toBe(longWordSequence);
  });

  it("корректно обрабатывает переносы строк", () => {
    const text = "Строка один.\n\nСтрока два.";
    const cues = splitIntoSubtitleCues(text, 90);
    expect(cues).toEqual(["Строка один.", "Строка два."]);
  });

  it("корректно обрабатывает аббревиатуры и сокращения", () => {
    // В зависимости от поддержки Intl.Segmenter в jsdom (Node.js),
    // разбиение может быть более точным, но мы проверяем базовую функциональность
    const text = "Я люблю яблоки, бананы и т.д. А ты?";
    const cues = splitIntoSubtitleCues(text, 90);
    // Главное, чтобы текст не потерялся и не разрезался слишком мелко
    expect(cues.join(" ")).toBe(text);
    // В идеале (с Intl.Segmenter) это будет ["Я люблю яблоки, бананы и т.д.", "А ты?"]
    // Но для надежности проверяем просто склейку и лимит
    expect(cues.length).toBeLessThanOrEqual(3); 
  });
});

describe("IrisSubtitles Component", () => {
  it("never overlays the thinking status on audio that is still playing", () => {
    render(<IrisSubtitles messages={[]} loading voiceState="speaking"
      playbackUtteranceId="pending" livePlaybackSegment="Речь уже идёт." />);
    expect(screen.getByText("Речь уже идёт.")).toBeInTheDocument();
    expect(screen.queryByText("Думаю . . .")).not.toBeInTheDocument();
  });

  it("shows the playing segment before its message arrives and clears interrupted speech", () => {
    const old: ChatMessage = { id: "old", utteranceId: "old-turn", role: "assistant", content: "Старый ответ." };
    const reply: ChatMessage = { id: "new", utteranceId: "new-turn", role: "assistant", content: "Новый ответ." };
    const onCueChange = vi.fn();
    const { rerender } = render(<IrisSubtitles messages={[old]} loading={false} voiceState="speaking"
      playbackUtteranceId="new-turn" livePlaybackSegment="Новый ответ." onCueChange={onCueChange} />);
    expect(screen.getByText("Новый ответ.")).toBeInTheDocument();
    expect(screen.queryByText("Старый ответ.")).not.toBeInTheDocument();
    rerender(<IrisSubtitles messages={[old, reply]} loading={false} voiceState="speaking"
      playbackUtteranceId="new-turn" livePlaybackSegment="Новый ответ." onCueChange={onCueChange} />);
    expect(screen.getByText("Новый ответ.")).toBeInTheDocument();
    rerender(<IrisSubtitles messages={[old, reply]} loading={false} voiceState="idle"
      playbackUtteranceId="new-turn" interrupted onCueChange={onCueChange} />);
    expect(screen.queryByText("Новый ответ.")).not.toBeInTheDocument();
    expect(onCueChange).toHaveBeenLastCalledWith("");
  });

  it("renders spoken markdown as readable text", () => {
    expect(subtitlePlainText("## Итог\n**Привет**, [мир](https://example.com) и `API`."))
      .toBe("Итог\nПривет, мир и API.");
    render(<IrisSubtitles messages={[{ id: "md", role: "assistant", content: "**Привет**, [мир](https://example.com)." }]}
      loading={false} voiceState="speaking" livePlaybackSegment="Привет, мир." />);
    expect(screen.getByText("Привет, мир.").closest("article")).toHaveClass("is-active-cue");
  });

  it("advances through repeated spoken segments without jumping back", () => {
    const messages: ChatMessage[] = [{ id: "repeat", role: "assistant", content: "Да.\nДа.\nДальше." }];
    const onCueChange = vi.fn();
    const { rerender } = render(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
      livePlaybackSegment="Да." livePlaybackRevision={1} onCueChange={onCueChange} />);
    rerender(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
      livePlaybackSegment="Да." livePlaybackRevision={2} onCueChange={onCueChange} />);
    const active = document.querySelector("[data-active-cue]");
    expect(active?.previousElementSibling?.textContent).toBe("Да.");
  });

  it("dismisses a completed cue after the linger and hides interrupted speech immediately", () => {
    vi.useFakeTimers();
    try {
      const onCueChange = vi.fn();
      const messages: ChatMessage[] = [{ id: "linger", role: "assistant", content: "Готово." }];
      const { rerender } = render(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
        livePlaybackSegment="Готово." onCueChange={onCueChange} />);
      rerender(<IrisSubtitles messages={messages} loading={false} voiceState="idle" onCueChange={onCueChange} />);
      expect(screen.getByText("Готово.")).toBeInTheDocument();
      act(() => vi.advanceTimersByTime(1800));
      expect(screen.queryByText("Готово.")).not.toBeInTheDocument();
      expect(onCueChange).toHaveBeenLastCalledWith("");
      rerender(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
        livePlaybackSegment="Готово." onCueChange={onCueChange} />);
      rerender(<IrisSubtitles messages={messages} loading={false} voiceState="stopping" onCueChange={onCueChange} />);
      expect(screen.queryByText("Готово.")).not.toBeInTheDocument();
    } finally { vi.useRealTimers(); }
  });

  it("advances short desktop cues without audio and publishes each readable fragment", () => {
    vi.useFakeTimers();
    try {
      const onCueChange = vi.fn();
      render(<IrisSubtitles messages={[{id:"silent",role:"assistant",content:"Первый фрагмент. Второй фрагмент. Третий фрагмент."}]}
        loading={false} voiceState="idle" cueMaxChars={20} silentPlayback onCueChange={onCueChange} />);
      expect(onCueChange).toHaveBeenLastCalledWith("Первый фрагмент.");
      act(() => vi.advanceTimersByTime(1400));
      expect(onCueChange).toHaveBeenLastCalledWith("Первый фрагмент.");
      act(() => vi.advanceTimersByTime(250));
      expect(onCueChange).toHaveBeenLastCalledWith("Второй фрагмент.");
      act(() => vi.advanceTimersByTime(1650));
      expect(onCueChange).toHaveBeenLastCalledWith("Третий фрагмент.");
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads completed live text while audio is unavailable, even if the voice request is still pending", () => {
    vi.useFakeTimers();
    try {
      const messages: ChatMessage[] = [{
        id: "local-message", utteranceId: "turn", role: "assistant",
        content: "Первая фраза.\nСледующая фраза.",
      }];
      const props = { messages, loading: true, voiceState: "thinking" as const, silentPlayback: true };
      const { rerender } = render(<IrisSubtitles {...props} />);
      act(() => vi.advanceTimersByTime(5000));
      expect(screen.queryByText("Следующая фраза.")).not.toBeInTheDocument();

      rerender(<IrisSubtitles {...props} completedUtteranceId="turn" />);
      act(() => vi.advanceTimersByTime(1650));
      expect(screen.getByText("Следующая фраза.").closest("article")).toHaveClass("is-active-cue");
    } finally {
      vi.useRealTimers();
    }
  });

  it("continues from the current cue when timed audio fails mid-reply", () => {
    vi.useFakeTimers();
    try {
      const messages: ChatMessage[] = [{
        id: "reply", role: "assistant", content: "Первая фраза.\nВторая фраза.\nПоследняя фраза.",
      }];
      const onCueChange = vi.fn();
      const { rerender } = render(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
        livePlaybackSegment="Вторая фраза." onCueChange={onCueChange} />);
      expect(onCueChange).toHaveBeenLastCalledWith("Вторая фраза.");

      rerender(<IrisSubtitles messages={messages} loading={false} voiceState="error" onCueChange={onCueChange} />);
      expect(onCueChange).toHaveBeenLastCalledWith("Вторая фраза.");
      act(() => vi.advanceTimersByTime(1650));
      expect(onCueChange).toHaveBeenLastCalledWith("Последняя фраза.");
    } finally {
      vi.useRealTimers();
    }
  });

  it("switches from the estimated reading pace back to real audio when playback starts", () => {
    vi.useFakeTimers();
    try {
      const messages: ChatMessage[] = [{
        id: "reply", role: "assistant", content: "Первая фраза.\nВторая фраза.\nПоследняя фраза.",
      }];
      const onCueChange = vi.fn();
      const { rerender } = render(<IrisSubtitles messages={messages} loading={false} voiceState="idle"
        silentPlayback onCueChange={onCueChange} />);
      act(() => vi.advanceTimersByTime(1650));
      expect(onCueChange).toHaveBeenLastCalledWith("Вторая фраза.");

      rerender(<IrisSubtitles messages={messages} loading={false} voiceState="speaking"
        livePlaybackSegment="Первая фраза." onCueChange={onCueChange} />);
      expect(onCueChange).toHaveBeenLastCalledWith("Первая фраза.");
      act(() => vi.advanceTimersByTime(3000));
      expect(onCueChange).toHaveBeenLastCalledWith("Первая фраза.");
    } finally {
      vi.useRealTimers();
    }
  });

  it("отображает статус размышления, когда loading=true", () => {
    render(
      <IrisSubtitles
        messages={[]}
        loading={true}
        voiceState="idle"
      />
    );
    expect(screen.getByText("Думаю . . .")).toBeInTheDocument();
  });

  it("отображает статус записи и распознавания голоса", () => {
    const { rerender } = render(
      <IrisSubtitles
        messages={[]}
        loading={false}
        voiceState="recording"
      />
    );
    expect(screen.getByText("Слушаю . . .")).toBeInTheDocument();

    rerender(
      <IrisSubtitles
        messages={[]}
        loading={false}
        voiceState="transcribing"
      />
    );
    expect(screen.getByText("Распознаю . . .")).toBeInTheDocument();
  });

  it("отображает субтитры для ответа ассистента", () => {
    const messages: ChatMessage[] = [
      { id: "u1", role: "user", content: "Привет" },
      { id: "a1", role: "assistant", content: "Привет! Рада тебя слышать." },
    ];
    render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="idle"
      />
    );
    expect(screen.getByText("Привет! Рада тебя слышать.")).toBeInTheDocument();
  });

  it("переключает активный фрагмент субтитров при смене livePlaybackSegment", () => {
    const messages: ChatMessage[] = [
      {
        id: "a1",
        role: "assistant",
        content: "Первая фраза ответа длинная. Вторая фраза ответа продолжается.",
      },
    ];
    const { rerender } = render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment="Первая фраза ответа длинная."
      />
    );
    expect(screen.getByText(/Первая фраза/)).toBeInTheDocument();

    rerender(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment="Вторая фраза ответа"
      />
    );
    expect(screen.getByText(/Вторая фраза/).closest("article")).toHaveClass("is-active-cue");
  });

  it("показывает следующую строку после запятой внутри одного аудиосегмента", () => {
    vi.useFakeTimers();
    const text = "Первая достаточно длинная часть фразы, вторая часть обязательно должна появиться на экране.";
    const messages: ChatMessage[] = [{ id: "a1", role: "assistant", content: text }];
    const cues = splitIntoSubtitleCues(text);
    expect(cues.length).toBeGreaterThan(1);

    render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment={text}
        livePlaybackDurationSeconds={2}
        livePlaybackRevision={1}
      />
    );

    act(() => vi.advanceTimersByTime(1200));
    expect(screen.getByText(cues[1]).closest("article")).toHaveClass("is-active-cue");
    vi.useRealTimers();
  });

  it("после завершения речи переносит последнюю строку вверх и делает её предыдущей", () => {
    const messages: ChatMessage[] = [
      { id: "a1", role: "assistant", content: "Ирис закончила эту реплику." },
    ];
    const { rerender } = render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment="Ирис закончила эту реплику."
      />
    );

    rerender(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="idle"
        livePlaybackSegment=""
      />
    );

    const completedCue = screen.getByText("Ирис закончила эту реплику.").closest("article");
    expect(completedCue).toHaveClass("is-previous", "is-fading-cue");
    expect(completedCue).toHaveAttribute("data-completed-cue", "true");
  });

  it("keeps progressive native chunks synchronized across chunk updates instead of racing through cues in Chunk 0", () => {
    vi.useFakeTimers();
    const content = "Первая фраза для синхронизации. Вторая фраза идёт следом. Третья фраза завершает блок.";
    const cues = splitIntoSubtitleCues(content);
    expect(cues.length).toBeGreaterThanOrEqual(3);
    const messages: ChatMessage[] = [{ id: "native-1", role: "assistant", content }];

    const { rerender } = render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment={content}
        livePlaybackDurationSeconds={0.48}
        livePlaybackElapsedSeconds={0}
        livePlaybackTotalDurationSeconds={6}
        livePlaybackRevision={1}
      />
    );

    act(() => vi.advanceTimersByTime(480));
    expect(screen.getByText(cues[0]).closest("article")).toHaveClass("is-active-cue");

    rerender(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment={content}
        livePlaybackDurationSeconds={1.6}
        livePlaybackElapsedSeconds={2.1}
        livePlaybackTotalDurationSeconds={6}
        livePlaybackRevision={2}
      />
    );
    act(() => vi.advanceTimersByTime(500));
    expect(screen.getByText(cues[1]).closest("article")).toHaveClass("is-active-cue");

    rerender(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment={content}
        livePlaybackDurationSeconds={1.8}
        livePlaybackElapsedSeconds={4.5}
        livePlaybackTotalDurationSeconds={6}
        livePlaybackRevision={3}
      />
    );
    expect(screen.getByText(cues[cues.length - 1]).closest("article")).toHaveClass("is-active-cue");
    vi.useRealTimers();
  });

  it("matches spoken subtitle segments even when visible message markdown differs", () => {
    vi.useFakeTimers();
    const messages: ChatMessage[] = [
      { id: "md-1", role: "assistant", content: "Сегодня **6 ноября**, проверяем `API` и идём дальше." },
    ];

    render(
      <IrisSubtitles
        messages={messages}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment="Сегодня 6 ноября, проверяем API и идём дальше."
        livePlaybackDurationSeconds={3}
        livePlaybackRevision={1}
      />
    );

    expect(screen.getByText(/6 ноября/).closest("article")).toHaveClass("is-active-cue");
    vi.useRealTimers();
  });

  it("does not reset intra-segment cue timers when streaming tokens append to the message", () => {
    vi.useFakeTimers();
    const segment = "Первое короткое предложение. Второе короткое предложение.";
    const cues = splitIntoSubtitleCues(segment, 45);
    expect(cues.length).toBeGreaterThanOrEqual(2);

    const view = render(
      <IrisSubtitles
        messages={[{ id: "stream-1", role: "assistant", content: segment }]}
        loading={true}
        voiceState="speaking"
        livePlaybackSegment={segment}
        livePlaybackDurationSeconds={2}
        livePlaybackRevision={1}
      />
    );
    expect(screen.getByText(cues[0]).closest("article")).toHaveClass("is-active-cue");

    act(() => { vi.advanceTimersByTime(600); });
    view.rerender(
      <IrisSubtitles
        messages={[{ id: "stream-1", role: "assistant", content: `${segment} Ещё текст.` }]}
        loading={true}
        voiceState="speaking"
        livePlaybackSegment={segment}
        livePlaybackDurationSeconds={2}
        livePlaybackRevision={1}
      />
    );

    act(() => { vi.advanceTimersByTime(600); });
    expect(screen.getByText(/Второе короткое предложение\./).closest("article")).toHaveClass("is-active-cue");
    vi.useRealTimers();
  });

  it("keeps a short opening cue readable before advancing to the next cue", () => {
    vi.useFakeTimers();
    const segment = "Ну смотри, сейчас я подробно расскажу про весь механизм работы этой штуки.";
    const cues = splitIntoSubtitleCues(segment, 45);
    expect(cues.length).toBeGreaterThanOrEqual(2);

    render(
      <IrisSubtitles
        messages={[{ id: "onset-1", role: "assistant", content: segment }]}
        loading={false}
        voiceState="speaking"
        livePlaybackSegment={segment}
        livePlaybackDurationSeconds={1.6}
        livePlaybackElapsedSeconds={0}
        livePlaybackRevision={1}
      />
    );

    expect(screen.getByText(cues[0]).closest("article")).toHaveClass("is-active-cue");
    act(() => { vi.advanceTimersByTime(300); });
    expect(screen.getByText(cues[0]).closest("article")).toHaveClass("is-active-cue");
    act(() => { vi.advanceTimersByTime(300); });
    expect(screen.getByText(cues[1]).closest("article")).toHaveClass("is-active-cue");
    vi.useRealTimers();
  });
});
