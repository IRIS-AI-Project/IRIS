import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { IrisSprite, type IrisExpression, type IrisMouth } from "./IrisSprite";
import { useIrisDesktopPose } from "./useIrisDesktopPose";
import { IRIS_WAIST_HEIGHT, isNearBottomSupport, type IrisFacing, type IrisPose } from "../iris-poses";

type BgTheme = "dark" | "light" | "checker";

const STAGE_WIDTH = 720;
const STAGE_HEIGHT = 440;
const MOUTH_CYCLE: IrisMouth[] = ["neutral", "slight", "wide", "round", "wide", "slight"];

export function Avatar2DPreview() {
  const [theme, setTheme] = useState<BgTheme>("dark");
  const [chest, setChest] = useState(false);
  const [scale, setScale] = useState<1 | 2>(2);
  const [visible, setVisible] = useState(true);
  const [expression, setExpression] = useState<IrisExpression>("neutral");
  const [manualMouth, setManualMouth] = useState<IrisMouth>("wide");
  const [autoSpeakCycle, setAutoSpeakCycle] = useState(true);
  const [speakingTick, setSpeakingTick] = useState(0);

  const spriteWidth = 96 * scale;
  const spriteHeight = (chest ? IRIS_WAIST_HEIGHT : 144) * scale;

  const [pos, setPos] = useState({ x: 360 - 96, y: STAGE_HEIGHT - 288 });
  const [dragging, setDragging] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [cursorX, setCursorX] = useState<number | null>(null);
  const dragOffset = useRef({ dx: 0, dy: 0 });
  const stageRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (expression !== "speaking" || !autoSpeakCycle) return;
    const timer = setInterval(() => setSpeakingTick(n => (n + 1) % MOUTH_CYCLE.length), 120);
    return () => clearInterval(timer);
  }, [expression, autoSpeakCycle]);

  const clampedPos = useMemo(
    () => ({
      x: Math.max(0, Math.min(pos.x, STAGE_WIDTH - spriteWidth)),
      y: chest ? STAGE_HEIGHT - spriteHeight : Math.max(0, Math.min(pos.y, STAGE_HEIGHT - spriteHeight)),
    }),
    [pos.x, pos.y, spriteWidth, spriteHeight, chest],
  );

  const rect = useMemo(
    () => ({ x: clampedPos.x, y: clampedPos.y, width: spriteWidth, height: spriteHeight }),
    [clampedPos.x, clampedPos.y, spriteWidth, spriteHeight],
  );
  const work = useMemo(() => ({ x: 0, y: 0, width: STAGE_WIDTH, height: STAGE_HEIGHT }), []);

  const poseState = useIrisDesktopPose({
    enabled: visible,
    desktopMode: chest ? "waist" : "full_body",
    rect,
    work,
    transforming: dragging,
    hover: hovered,
    openPanel: null,
    speaking: expression === "speaking",
    loading: expression === "thinking",
    microphoneActive: expression === "listening",
    cursorX,
    lieIdleMs: 6000,
    onSnapToBottomSupport: () => {
      setPos(prev => ({ ...prev, y: STAGE_HEIGHT - spriteHeight }));
    },
  });

  const stageStyle: CSSProperties =
    theme === "dark"
      ? { background: "#0f111a", color: "#eef0f7" }
      : theme === "light"
        ? { background: "#f5f7fb", color: "#151824" }
        : {
            backgroundColor: "#2e323e",
            backgroundImage:
              "linear-gradient(45deg, #3c4150 25%, transparent 25%), linear-gradient(-45deg, #3c4150 25%, transparent 25%), linear-gradient(45deg, transparent 75%, #3c4150 75%), linear-gradient(-45deg, transparent 75%, #3c4150 75%)",
            backgroundSize: "16px 16px",
            backgroundPosition: "0 0, 0 8px, 8px -8px, -8px 0",
            color: "#eef0f7",
          };

  const activeMouth: IrisMouth =
    expression === "speaking" ? (autoSpeakCycle ? MOUTH_CYCLE[speakingTick] : manualMouth) : "neutral";
  const nearSupport = !chest && isNearBottomSupport(rect, work);

  return (
    <main
      style={{
        minHeight: "100vh",
        padding: 20,
        display: "grid",
        gap: 16,
        justifyContent: "center",
        alignContent: "start",
        background: "#13151f",
        color: "#eef0f7",
        fontFamily: "var(--font-ui, system-ui, sans-serif)",
      }}
      data-testid="avatar-2d-preview"
    >
      <header style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "center", justifyContent: "space-between", width: STAGE_WIDTH }}>
        <div>
          <h1 style={{ margin: 0, fontSize: 18 }}>2D Iris — превью поз, кадрирования и переходов</h1>
          <p style={{ margin: "4px 0 0", fontSize: 12, opacity: 0.78 }} data-testid="preview-status">
            pose={poseState.pose} · facing={poseState.facing} · crop={chest ? "По пояс" : "Целиком"} · {scale}× · {visible ? "видима" : "скрыта"}
          </p>
        </div>
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          {(["dark", "light", "checker"] as BgTheme[]).map(t => (
            <button key={t} type="button" onClick={() => setTheme(t)} aria-pressed={theme === t}>
              {t === "dark" ? "Тёмный фон" : t === "light" ? "Светлый фон" : "Шахматка"}
            </button>
          ))}
          <button type="button" onClick={() => setChest(c => !c)} aria-pressed={chest}>
            {chest ? "Режим: По пояс" : "Режим: Целиком"}
          </button>
          <button type="button" onClick={() => setScale(s => (s === 2 ? 1 : 2))}>
            Масштаб: {scale}×
          </button>
          <button type="button" onClick={() => setVisible(v => !v)}>
            {visible ? "Скрыть аватара" : "Показать аватара"}
          </button>
        </div>
      </header>

      <div
        ref={stageRef}
        data-testid="preview-stage"
        style={{
          ...stageStyle,
          position: "relative",
          width: STAGE_WIDTH,
          height: STAGE_HEIGHT,
          borderRadius: 16,
          border: "1px solid rgba(136, 98, 209, 0.35)",
          overflow: "hidden",
          userSelect: "none",
        }}
        onPointerEnter={() => setHovered(true)}
        onPointerLeave={() => {
          setHovered(false);
          setDragging(false);
        }}
        onPointerMove={event => {
          const bounds = stageRef.current?.getBoundingClientRect();
          if (!bounds) return;
          const lx = event.clientX - bounds.left;
          const ly = event.clientY - bounds.top;
          setCursorX(lx);
          if (dragging) {
            setPos({
              x: lx - dragOffset.current.dx,
              y: ly - dragOffset.current.dy,
            });
          }
        }}
        onPointerUp={() => setDragging(false)}
      >
        <div
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 0,
            height: 140,
            borderTop: `1px dashed ${nearSupport ? "rgba(165, 130, 220, 0.65)" : "rgba(148, 163, 184, 0.28)"}`,
            pointerEvents: "none",
          }}
        />
        <span
          style={{
            position: "absolute",
            left: 12,
            bottom: 116,
            fontSize: 11,
            opacity: 0.72,
            pointerEvents: "none",
          }}
        >
          Опора рабочего стола (отпустите здесь в режиме «Целиком» → полёт → посадка → сидит → лежит через 6с)
        </span>

        <div
          data-testid="preview-avatar-box"
          style={{
            position: "absolute",
            left: rect.x,
            top: rect.y,
            width: rect.width,
            height: rect.height,
            cursor: dragging ? "grabbing" : "grab",
          }}
          onPointerDown={event => {
            const bounds = stageRef.current?.getBoundingClientRect();
            if (!bounds) return;
            dragOffset.current = {
              dx: event.clientX - bounds.left - rect.x,
              dy: event.clientY - bounds.top - rect.y,
            };
            setDragging(true);
          }}
        >
          <IrisSprite
            visible={visible}
            chest={chest}
            pose={poseState.pose}
            facing={poseState.facing}
            expression={expression}
            mouth={activeMouth}
            style={{ width: spriteWidth, height: spriteHeight }}
          />
        </div>
      </div>

      <section style={{ display: "grid", gap: 10, width: STAGE_WIDTH }}>
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
          <span style={{ fontSize: 12, opacity: 0.8 }}>Поза:</span>
          {([
            ["auto", "Авто"],
            ["idle", "Стойка"],
            ["hold", "Удержание"],
            ["flight", "Полёт"],
            ["landing", "Посадка"],
            ["sit", "Сидит"],
            ["lie", "Лежит"],
          ] as Array<[IrisPose | "auto", string]>).map(([value, label]) => (
            <button
              key={value}
              type="button"
              aria-pressed={poseState.debugPose === value}
              onClick={() => poseState.setDebugPose(value)}
            >
              {label}
            </button>
          ))}
          <button type="button" onClick={() => poseState.playLandingPreview()}>
            Полёт → посадка (превью)
          </button>
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
          <span style={{ fontSize: 12, opacity: 0.8 }}>Направление:</span>
          {([
            ["auto", "Авто"],
            ["left", "Влево"],
            ["right", "Вправо"],
          ] as Array<[IrisFacing | "auto", string]>).map(([value, label]) => (
            <button
              key={value}
              type="button"
              aria-pressed={poseState.debugFacing === value}
              onClick={() => poseState.setDebugFacing(value)}
            >
              {label}
            </button>
          ))}
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
          <span style={{ fontSize: 12, opacity: 0.8 }}>Эмоция и речь:</span>
          {([
            ["neutral", "Нейтральная"],
            ["listening", "Слушает"],
            ["thinking", "Думает"],
            ["speaking", "Говорит"],
          ] as Array<[IrisExpression, string]>).map(([value, label]) => (
            <button
              key={value}
              type="button"
              aria-pressed={expression === value}
              onClick={() => setExpression(value)}
            >
              {label}
            </button>
          ))}
          {expression === "speaking" && (
            <>
              <button type="button" onClick={() => setAutoSpeakCycle(c => !c)}>
                {autoSpeakCycle ? "Авто-рот: вкл" : "Авто-рот: выкл"}
              </button>
              {!autoSpeakCycle && (["neutral", "slight", "wide", "round"] as IrisMouth[]).map(m => (
                <button key={m} type="button" onClick={() => setManualMouth(m)} aria-pressed={manualMouth === m}>
                  {m}
                </button>
              ))}
            </>
          )}
        </div>
      </section>
    </main>
  );
}
