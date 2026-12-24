// Helpers and the cartoon cast. Everything is SVG drawn from a time value, so renders are deterministic.
import React from "react";
import { Easing, interpolate } from "remotion";

export const TOTAL = 30.5;
export const C = {
  ink: "#241a3a", yellow: "#ffd23f", coral: "#ff5d5d", sky: "#6fd3ff", purple: "#7b5cff",
  pink: "#ff8fc7", cream: "#fff6e0", green: "#2ed47a", white: "#ffffff", brown: "#c9713a", brownDark: "#9c5228",
};
export const FONT = "Lilita, sans-serif";
const S = { stroke: C.ink, strokeWidth: 10, strokeLinejoin: "round", strokeLinecap: "round" } as const;

export const ramp = (t: number, a: number, b: number, from = 0, to = 1, easing: (x: number) => number = Easing.bezier(0.16, 1, 0.3, 1)) =>
  interpolate(t, [a, b], [from, to], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing });
/** 0 -> 1 with a cartoon overshoot. */
export const pop = (t: number, at: number, dur = 0.45) => ramp(t, at, at + dur, 0, 1, Easing.out(Easing.back(2.4)));
/** Decaying shake after an impact. */
export const shake = (t: number, at: number, amp = 26) => (t < at ? 0 : Math.sin((t - at) * 75) * amp * Math.exp(-(t - at) * 9));
export const G: React.FC<{ x?: number; y?: number; s?: number; sx?: number; sy?: number; r?: number; o?: number; children: React.ReactNode }> = ({ x = 0, y = 0, s = 1, sx = 1, sy = 1, r = 0, o = 1, children }) => (
  <g opacity={o} transform={`translate(${x} ${y}) rotate(${r}) scale(${s * sx} ${s * sy})`}>{children}</g>
);
export const Txt: React.FC<{ x?: number; y?: number; size: number; fill?: string; children: React.ReactNode; outline?: number; anchor?: "start" | "middle" }> = ({ x = 0, y = 0, size, fill = C.ink, children, outline = 0, anchor = "middle" }) => (
  <text x={x} y={y} fontFamily={FONT} fontSize={size} fill={fill} textAnchor={anchor} stroke={outline ? C.ink : undefined} strokeWidth={outline} strokeLinejoin="round" paintOrder="stroke">{children}</text>
);

/** Slowly turning sunburst backdrop. */
export const Burst: React.FC<{ t: number; a: string; b: string; cy?: number; speed?: number }> = ({ t, a, b, cy = 760, speed = 6 }) => (
  <>
    <rect width={1080} height={1920} fill={a} />
    <g transform={`translate(540 ${cy}) rotate(${t * speed})`} fill={b}>
      {Array.from({ length: 12 }, (_, i) => <path key={i} d="M0 0L-210 -1700L210 -1700Z" transform={`rotate(${i * 30})`} />)}
    </g>
  </>
);
export const Ground: React.FC<{ y: number; fill: string }> = ({ y, fill }) => (
  <><rect x={-300} y={y} width={1680} height={1300} fill={fill} /><path d={`M-300 ${y}H1380`} {...S} /></>
);

type Mood = "worried" | "happy" | "wow";
const Eyes: React.FC<{ t: number; look: number; gap?: number; r?: number }> = ({ t, look, gap = 48, r = 34 }) => {
  const blink = (t % 2.3) > 2.18 ? 0.1 : 1;
  return (
    <>
      {[-1, 1].map((k) => (
        <g key={k} transform={`translate(${k * gap} 0) scale(1 ${blink})`}>
          <circle r={r} fill={C.white} {...S} strokeWidth={8} />
          <circle cx={look * r * 0.4} r={r * 0.5} fill={C.ink} /><circle cx={look * r * 0.4 + r * 0.16} cy={-r * 0.18} r={r * 0.16} fill={C.white} />
        </g>
      ))}
    </>
  );
};

/** The app: a little rounded icon with legs. Origin is the ground between its feet. */
export const Appy: React.FC<{ t: number; walk?: number; look?: number; mood?: Mood; color?: string; sweat?: boolean; armsUp?: boolean }> = ({ t, walk = 0, look = 0, mood = "happy", color = C.sky, sweat, armsUp }) => {
  const st = Math.sin(walk), lift = Math.abs(Math.cos(walk)) * 10;
  const leg = (k: number) => {
    const p = k * st;
    return <path key={k} d={`M${k * 48} -80 Q${k * 48 + p * 20} -40 ${k * 48 + p * 40} ${-8 - Math.max(0, Math.cos(walk) * k) * 24} h34`} fill="none" {...S} strokeWidth={18} />;
  };
  return (
    <g>
      {[-1, 1].map(leg)}
      <g transform={`translate(0 ${-lift})`}>
        {[-1, 1].map((k) => (
          <path key={k} d={armsUp ? `M${k * 118} -190 Q${k * 180} -230 ${k * 170} -310` : `M${k * 118} -170 Q${k * 165} -150 ${k * 150 + st * k * 14} -100`} fill="none" {...S} strokeWidth={18} />
        ))}
        <rect x={-125} y={-320} width={250} height={250} rx={62} fill={color} {...S} />
        <path d="M-88 -262Q-80 -290 -46 -292" fill="none" stroke={C.white} strokeWidth={14} strokeLinecap="round" opacity={0.8} />
        <g transform="translate(0 -218)"><Eyes t={t} look={look} /></g>
        {mood === "happy" && <path d="M-44 -148Q0 -84 44 -148Z" fill={C.coral} {...S} strokeWidth={8} />}
        {mood === "worried" && <path d="M-38 -124Q-19 -148 0 -128T38 -128" fill="none" {...S} />}
        {mood === "wow" && <ellipse cy={-126} rx={22} ry={28} fill={C.coral} {...S} strokeWidth={8} />}
        {sweat && [0, 0.5].map((o) => {
          const p = (t * 1.3 + o) % 1;
          return <path key={o} d="M0 0C-16 22 -16 38 0 38S16 22 0 0Z" fill="#dff6ff" {...S} strokeWidth={6} opacity={1 - p} transform={`translate(${140 + p * 50} ${-330 - Math.sin(p * 3) * 50 + p * 60})`} />;
        })}
      </g>
    </g>
  );
};

/** Overstuffed backpack. Origin is bottom centre; `open` lifts the flap. */
export const Backpack: React.FC<{ open?: number }> = ({ open = 0 }) => (
  <g>
    <path d="M-60 -520Q0 -610 60 -520" fill="none" {...S} strokeWidth={24} />
    <path d="M-210 -40C-262 -210 -238 -500 0 -520C238 -500 262 -210 210 -40Q205 0 150 0H-150Q-205 0 -210 -40Z" fill={C.brown} {...S} strokeWidth={12} />
    <rect x={-135} y={-190} width={270} height={160} rx={34} fill={C.brownDark} {...S} />
    <path d="M-135 -130H135" {...S} fill="none" /><circle cy={-112} r={14} fill={C.yellow} {...S} strokeWidth={7} />
    <g transform={`translate(0 -450) scale(1 ${1 - open * 1.9}) translate(0 450)`}>
      <path d="M-222 -330C-215 -480 -130 -522 0 -524C130 -522 215 -480 222 -330Q0 -230 -222 -330Z" fill={C.coral} {...S} strokeWidth={12} />
      <rect x={-26} y={-322} width={52} height={74} rx={12} fill={C.yellow} {...S} strokeWidth={8} />
    </g>
    {open > 0.5 && <ellipse cy={-425} rx={205} ry={78 * open} fill={C.ink} />}
  </g>
);

/** The stowaway: a huge browser window with googly eyes. Centred on the origin. */
export const Browser: React.FC<{ t: number; look?: number }> = ({ t, look = 0 }) => (
  <g>
    {[-1, 1].map((k) => <path key={k} d={`M${k * 320} 60Q${k * 430} ${20 + Math.sin(t * 9) * 30} ${k * 410} ${-110 + Math.sin(t * 9 + k) * 34}`} fill="none" {...S} strokeWidth={26} />)}
    <rect x={-330} y={-260} width={660} height={520} rx={40} fill={C.white} {...S} strokeWidth={12} />
    <path d="M-330 -150V-220Q-330 -260 -290 -260H290Q330 -260 330 -220V-150Z" fill={C.purple} {...S} strokeWidth={12} />
    {[C.coral, C.yellow, C.green].map((c, i) => <circle key={c} cx={-280 + i * 48} cy={-206} r={16} fill={c} {...S} strokeWidth={6} />)}
    <rect x={-130} y={-234} width={420} height={56} rx={28} fill={C.white} {...S} strokeWidth={7} />
    <Txt x={-104} y={-193} size={36} anchor="start">www.so-heavy.com</Txt>
    <g transform="translate(0 -20)"><Eyes t={t + 0.7} look={look} gap={100} r={74} /></g>
    <path d="M-150 100Q0 260 150 100Z" fill={C.coral} {...S} strokeWidth={12} />
    <path d="M-60 108V138H0V108M0 138H60V108" fill={C.white} {...S} strokeWidth={7} />
  </g>
);

export const RMARK = "M603 304H885C965 304 1020 358 1020 430C1020 500 962 552 877 562L1013 713H870L679 487H836C882 487 908 464 908 436C908 406 884 385 852 385H689L606 687H487Z";
export const Mark: React.FC<{ w: number; fill?: string }> = ({ w, fill = C.white }) => (
  <g transform={`scale(${w / 545}) translate(-752 -508)`}><path d={RMARK} fill={fill} /></g>
);

/** Rendrix as a friendly painter robot. Origin between its feet; `arm` is the brush-hand position. */
export const Robot: React.FC<{ t: number; look?: number; arm?: [number, number]; paint?: string }> = ({ t, look = 0, arm = [210, -190], paint = C.green }) => {
  const bob = Math.sin(t * 7) * 6;
  return (
    <g>
      {[-1, 1].map((k) => <path key={k} d={`M${k * 60} -70V-10h${k * 34}`} fill="none" {...S} strokeWidth={24} />)}
      <g transform={`translate(0 ${bob})`}>
        <path d="M-140 -200Q-205 -170 -180 -100" fill="none" {...S} strokeWidth={22} />
        <rect x={-140} y={-270} width={280} height={210} rx={46} fill={C.ink} {...S} />
        <g transform="translate(0 -165)"><Mark w={150} /></g>
        <path d="M0 -540V-490" {...S} strokeWidth={12} /><circle cy={-552} r={20} fill={C.coral} {...S} strokeWidth={8} />
        <rect x={-165} y={-490} width={330} height={210} rx={70} fill={C.white} {...S} strokeWidth={12} />
        <g transform="translate(0 -400)"><Eyes t={t} look={look} gap={66} r={42} /></g>
        <path d="M-36 -330Q0 -300 36 -330" fill="none" {...S} />
      </g>
      <path d={`M140 ${-200 + bob}Q${(140 + arm[0]) / 2} ${arm[1] + 90} ${arm[0]} ${arm[1]}`} fill="none" {...S} strokeWidth={22} />
      <g transform={`translate(${arm[0]} ${arm[1]}) rotate(28)`}>
        <rect x={-11} y={-110} width={22} height={150} rx={9} fill={C.brown} {...S} strokeWidth={7} />
        <rect x={-22} y={-140} width={44} height={36} fill="#c9ccd6" {...S} strokeWidth={7} />
        <path d="M-26 -140Q-34 -190 0 -218Q34 -190 26 -140Z" fill={paint} {...S} strokeWidth={7} />
      </g>
    </g>
  );
};

export const Museum: React.FC = () => (
  <g>
    <rect x={-380} y={-60} width={760} height={60} fill="#d9cdb4" {...S} strokeWidth={12} />
    <rect x={-330} y={-360} width={660} height={300} fill="#f2e7cd" {...S} strokeWidth={12} />
    {[-270, -135, 0, 135, 270].map((x) => <rect key={x} x={x - 32} y={-350} width={64} height={290} rx={10} fill={C.white} {...S} />)}
    <path d="M-390 -360L0 -580L390 -360Z" fill={C.coral} {...S} strokeWidth={12} />
    <Txt y={-400} size={78} fill={C.white} outline={12}>MUSEUM</Txt>
    <path d="M0 -580V-690" {...S} /><path d="M0 -690L90 -662L0 -634Z" fill={C.yellow} {...S} strokeWidth={8} />
  </g>
);

/** A kid's cat drawing on paper. */
export const Drawing: React.FC = () => (
  <g>
    <rect x={-85} y={-105} width={170} height={210} rx={8} fill={C.white} {...S} strokeWidth={8} />
    <g fill="none" stroke={C.purple} strokeWidth={8} strokeLinecap="round" strokeLinejoin="round">
      <path d="M-46 8Q-52 -30 -42 -62L-18 -40Q0 -46 18 -40L42 -62Q52 -30 46 8Q0 58 -46 8Z" /><path d="M-18 -8v2M18 -8v2M-10 16Q0 26 10 16M-72 0L-52 6M72 0L52 6" />
    </g>
    <path d="M-60 78H60" stroke={C.green} strokeWidth={10} strokeLinecap="round" />
  </g>
);
export const Phone: React.FC<{ w: number; h: number; children: React.ReactNode }> = ({ w, h, children }) => (
  <g><rect x={-w / 2 - 22} y={-h / 2 - 22} width={w + 44} height={h + 44} rx={48} fill={C.ink} />{children}</g>
);
