import type { SkillId } from "./useSkillsCatalog";

/** Subtle architectural SVG watermarks placed behind skill cards. */
export function SkillWatermark({ id }: { id: SkillId }) {
  if (id === "web_search") {
    return (
      <svg className="skills-card-watermark" viewBox="0 0 220 140" fill="none" aria-hidden="true" focusable="false">
        <circle cx="152" cy="48" r="70" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.45" />
        <circle cx="152" cy="48" r="46" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.7" strokeDasharray="4 6" />
        <circle cx="152" cy="48" r="22" stroke="currentColor" strokeWidth="1.5" />
        <path d="M82 48h140M152 -12v120" stroke="currentColor" strokeWidth="1" strokeOpacity="0.35" />
        <path d="m168 64 26 26" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeOpacity="0.8" />
      </svg>
    );
  }

  if (id === "reminders") {
    return (
      <svg className="skills-card-watermark" viewBox="0 0 220 140" fill="none" aria-hidden="true" focusable="false">
        <path d="M108 16a64 64 0 0 1 88 88" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.4" strokeLinecap="round" />
        <path d="M120 34a46 46 0 0 1 60 60" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.65" strokeLinecap="round" strokeDasharray="3 6" />
        <circle cx="154" cy="54" r="26" stroke="currentColor" strokeWidth="1.35" strokeOpacity="0.85" />
        <path d="M154 38v16l11 7" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="154" cy="20" r="2.5" fill="currentColor" fillOpacity="0.6" />
        <circle cx="188" cy="54" r="2.5" fill="currentColor" fillOpacity="0.6" />
      </svg>
    );
  }

  if (id === "text_editor") {
    return (
      <svg className="skills-card-watermark" viewBox="0 0 220 140" fill="none" aria-hidden="true" focusable="false">
        <rect x="92" y="16" width="112" height="92" rx="18" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.5" />
        <path d="M112 38h68M112 54h52M112 70h38" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeOpacity="0.6" />
        <path d="M98 98c24-2 40-18 58-42 9-12 22-22 36-26-5 14-14 28-26 38-20 18-42 28-68 30Z" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
        <circle cx="192" cy="30" r="3" fill="currentColor" fillOpacity="0.7" />
      </svg>
    );
  }

  return (
    <svg className="skills-card-watermark" viewBox="0 0 220 140" fill="none" aria-hidden="true" focusable="false">
      <circle cx="154" cy="52" r="56" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.55" />
      <ellipse cx="154" cy="52" rx="28" ry="56" stroke="currentColor" strokeWidth="1.2" strokeOpacity="0.65" />
      <ellipse cx="154" cy="52" rx="56" ry="20" stroke="currentColor" strokeWidth="1.2" strokeOpacity="0.55" />
      <circle cx="122" cy="32" r="3.5" fill="currentColor" fillOpacity="0.85" />
      <circle cx="182" cy="68" r="3" fill="currentColor" fillOpacity="0.65" />
    </svg>
  );
}

/** Modular squircle constellation watermark for the Skills hero plate. */
export function SkillsHeroWatermark() {
  return (
    <svg className="skills-hero-watermark" viewBox="0 0 280 140" fill="none" aria-hidden="true" focusable="false">
      <rect x="116" y="14" width="52" height="52" rx="16" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.5" />
      <rect x="180" y="14" width="52" height="52" rx="16" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.85" />
      <rect x="148" y="76" width="52" height="52" rx="16" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.65" />
      <rect x="212" y="76" width="52" height="52" rx="16" stroke="currentColor" strokeWidth="1.25" strokeOpacity="0.35" strokeDasharray="4 5" />
      <path d="M168 40h12M174 66v10M200 102h12" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeOpacity="0.7" />
      <circle cx="206" cy="40" r="5" stroke="currentColor" strokeWidth="1.5" />
      <circle cx="142" cy="40" r="3" fill="currentColor" fillOpacity="0.7" />
      <circle cx="174" cy="102" r="3" fill="currentColor" fillOpacity="0.7" />
    </svg>
  );
}
