import { useId, type KeyboardEvent } from "react";
import {
  Languages,
  Sparkles,
  AlignLeft,
  MessageCircle,
  List,
  CheckCheck,
  Mic,
  Headphones,
  AudioLines,
  AppWindow,
  PanelsTopLeft,
  PencilLine,
  SpellCheck,
  ListChecks,
  CircleHelp,
  FileText,
  Calendar,
  Clock,
  Folder,
  Flower2,
  ArrowUpRight,
  type LucideIcon,
} from "lucide-react";
import { directions, label, reserved, row, type Menu } from "./model";

export const icons: [string, LucideIcon][] = [
  ["Сообщение", MessageCircle],
  ["Искра", Sparkles],
  ["Правка", PencilLine],
  ["Список", List],
  ["Перевод", Languages],
  ["Проверка", CheckCheck],
];
const symbols: Record<string, LucideIcon> = {
  translate: Languages,
  fix: SpellCheck,
  editor: PencilLine,
  programs: PanelsTopLeft,
  voice: AudioLines,
  mic: Mic,
  iris: AppWindow,
  summary: AlignLeft,
  reply: MessageCircle,
  rewrite: Sparkles,
  tasks: ListChecks,
  bullets: List,
  explain: CircleHelp,
  calendar: Calendar,
  clock: Clock,
  files: Folder,
  greet: Flower2,
  ru: Languages,
  en: Languages,
  review: CheckCheck,
  layout: ArrowUpRight,
};
function point(r: number, degrees: number) {
  const a = (degrees * Math.PI) / 180;
  return [r * Math.sin(a), -r * Math.cos(a)];
}
function wedge(r: number, R: number, angle: number) {
  const p = point;
  return [
    "M",
    p(r, -angle + 5),
    "Q",
    p(r, -angle),
    p(r + 9, -angle),
    "L",
    p(R - 12, -angle),
    "Q",
    p(R, -angle),
    p(R, -angle + 5),
    "A",
    R,
    R,
    0,
    0,
    1,
    p(R, angle - 5),
    "Q",
    p(R, angle),
    p(R - 12, angle),
    "L",
    p(r + 9, angle),
    "Q",
    p(r, angle),
    p(r, angle - 5),
    "A",
    r,
    r,
    0,
    0,
    0,
    p(r, -angle + 5),
    "Z",
  ].join(" ");
}

interface Props {
  menu: Menu;
  slot: number;
  selected: boolean;
  choose: (position: number) => void;
  focus: (index: number) => void;
}
export function Wheel({ menu, slot, selected, choose, focus }: Props) {
  const face = useId();
  const items = row(menu, slot, selected);
  const fixed = reserved(menu, items[0]);
  const fan = fixed ? [fixed, ...items.slice(1)] : items.slice(1);
  function slice(id: string, index: number, child: boolean) {
    const offset = fan[0] === "mic" ? [0, 42, -42, 72][index] : (index - (fan.length - 1) / 2) * 30;
    const angle = child ? slot * 60 + offset : index * 60;
    const name = label(menu, id);
    const custom = menu.custom.find((c) => c.id === id);
    const Icon = custom ? icons[custom.icon][1] : (symbols[id] ?? FileText);
    const [x, y] = point(child ? 230 : 56, angle);
    const [tx, ty] = point(child ? 230 : 126, angle);
    const parts = name.length > 10 && name.includes(" ") ? name.split(/ (.*)/).slice(0, 2) : [name];
    const click = () => (child ? focus(index) : choose(index));
    const keyDown = (event: KeyboardEvent) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        click();
      }
    };
    if (child && id === "mic") {
      const radians = (angle * Math.PI) / 180;
      const cos = Math.cos(radians);
      const reverse = cos < -0.001 || (Math.abs(cos) <= 0.001 && Math.sin(radians) < 0);
      const step = reverse ? -14 : 14;
      return (
        <g key="media" role="button" aria-label="Микрофон и звук во время разговора"
          tabIndex={0} className="bm-slice bm-child" onClick={click} onKeyDown={keyDown}>
          <title>Микрофон и звук во время разговора</title>
          {[Mic, Headphones].map((Glyph, k) => {
            const direction = angle + (k ? step : -step);
            const [x, y] = point(234, direction);
            return (
              <g key={k}>
                <path className="bm-tile" transform={`rotate(${direction})`} d={wedge(187, 281, 13)} />
                <Glyph x={x - 14} y={y - 14} size={28} />
              </g>
            );
          })}
        </g>
      );
    }
    return (
      <g
        key={(child ? "edge" : "main") + index}
        tabIndex={0}
        role="button"
        onClick={click}
        onKeyDown={keyDown}
        aria-label={(child ? "У края" : directions[index]) + ", " + name}
        aria-pressed={child ? undefined : slot === index}
        className={child ? "bm-slice bm-child" : "bm-slice"}
      >
        <title>{name}</title>
        <g transform={"rotate(" + angle + ")"}>
          <path className="bm-tile" d={child ? wedge(187, 280, 13.7) : wedge(35, 178, 27)} />
          {!child && (
            <path
              className={menu.sectors[index].length === 2 ? "bm-icon paired" : "bm-icon"}
              d={wedge(35, 76, 27)}
            />
          )}
        </g>
        {!child && <Icon x={x - 11} y={y - 11} size={22} strokeWidth={2} color="#252525" />}
        {parts.map((part, n) => (
          <text key={n} x={tx} y={ty + 18 * (n - (parts.length - 1) / 2)}>
            {part.length > 11 ? part.slice(0, 9) + "…" : part}
          </text>
        ))}
      </g>
    );
  }
  return (
    <svg viewBox="-289 -289 578 578" role="group" aria-label="Секторы Bloom" className="bm-wheel">
      {menu.sectors.map((_, i) => slice(row(menu, i, selected)[0], i, false))}
      {fan.map((id, i) => slice(id, i, true))}
      <g role="img" aria-label="Спросить Iris">
        <title>Спросить Iris</title>
        <defs>
          <radialGradient id={face} cx=".45" cy=".2" r=".83">
            <stop stopColor="#fff5fa" />
            <stop offset=".65" stopColor="#edd8fa" />
            <stop offset="1" stopColor="#b99bd5" />
          </radialGradient>
        </defs>
        <path
          fill={"url(#" + face + ")"}
          d="M-23 13Q-32 -4 -21 -16Q-15 -28 -6 -23Q3 -34 12 -23Q24 -23 25 -11Q32 2 22 17Q6 29 -15 21Z"
        />
        <path
          d="M-20 1Q-30 -6 -22 -16Q-15 -24 -2 -19Q-10 -7 -20 1 M4 -20Q25 -22 24 -3Q12 -5 4 -20"
          fill="#ead0f5"
        />
        <path d="M-25 8Q-18 7 -9 18Q0 23 14 15Q24 8 26 12Q20 28 -3 26Q-20 26 -25 8" fill="#d0b1df" />
        <g fill="#382d43">
          <ellipse cx="-8" cy="2" rx="2.8" ry="4.3" />
          <ellipse cx="9" cy="2" rx="2.8" ry="4.3" />
        </g>
      </g>
    </svg>
  );
}
