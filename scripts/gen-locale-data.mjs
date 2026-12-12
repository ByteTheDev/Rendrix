#!/usr/bin/env node
// Generates engine/crates/rendrix-js/src/prelude/locale-data.js from CLDR JSON.
//
// Rendrix ships no ICU, so the locale data behind `Intl` is a curated CLDR subset: month and
// weekday names, the handful of numeric patterns, currency symbols/names, relative-time patterns
// and the plural rules as written in CLDR. Everything a formatter can derive (grouping positions,
// compact scaling, currency decimals) is left to `prelude/intl.js`.
//
//   node scripts/gen-locale-data.mjs
//   node scripts/gen-locale-data.mjs --locales=en-US,de-DE --cldr=48.0.0
//
// CLDR JSON is downloaded from unpkg on first run and cached (default: the OS temp dir). Adding a
// locale is: add its tag here, regenerate, and add formatted-output tests in
// engine/crates/rendrix-js/src/intl_tests.rs. See docs/LOCALES.md.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const args = Object.fromEntries(
  process.argv.slice(2).map((a) => {
    const m = /^--([^=]+)(?:=(.*))?$/.exec(a);
    return m ? [m[1], m[2] ?? 'true'] : [a, 'true'];
  }),
);
const CLDR = args.cldr ?? '48.0.0';
const LOCALES = (args.locales ?? 'en-US,en-GB,de-DE,fr-FR,es-ES,ja-JP').split(',');
const CACHE = args.cache ?? path.join(os.tmpdir(), `rendrix-cldr-${CLDR}`);
const OUT = args.out ?? 'engine/crates/rendrix-js/src/prelude/locale-data.js';

const FILES = { 'dates/ca-gregorian': 'cldr-dates-full', 'dates/dateFields': 'cldr-dates-full', 'numbers/numbers': 'cldr-numbers-full', 'numbers/currencies': 'cldr-numbers-full' };

const cacheName = (kind, tag) => `${FILES[kind]}_main_${tag}_${kind.split('/')[1]}.json`;

async function fetchJson(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  return res.json();
}

async function load(kind, tag) {
  const name = cacheName(kind, tag);
  const file = path.join(CACHE, name);
  if (fs.existsSync(file)) {
    const text = fs.readFileSync(file, 'utf8');
    try {
      return JSON.parse(text);
    } catch {
      /* truncated download: fall through and fetch again */
    }
  }
  fs.mkdirSync(CACHE, { recursive: true });
  const url = `https://unpkg.com/${FILES[kind]}@${CLDR}/main/${tag}/${kind.split('/')[1]}.json`;
  const json = await fetchJson(url);
  fs.writeFileSync(file, JSON.stringify(json));
  return json;
}

async function loadOptional(kind, tag) {
  try {
    return await load(kind, tag);
  } catch {
    return null;
  }
}

async function loadSupplemental(name) {
  const file = path.join(CACHE, `cldr-core_supplemental_${name}.json`);
  if (fs.existsSync(file)) return JSON.parse(fs.readFileSync(file, 'utf8'));
  fs.mkdirSync(CACHE, { recursive: true });
  const json = await fetchJson(`https://unpkg.com/cldr-core@${CLDR}/supplemental/${name}.json`);
  fs.writeFileSync(file, JSON.stringify(json));
  return json;
}

const merge = (base, over) => {
  if (over === undefined || over === null) return base;
  if (typeof over !== 'object' || Array.isArray(over)) return over;
  const out = { ...(base && typeof base === 'object' && !Array.isArray(base) ? base : {}) };
  for (const [k, v] of Object.entries(over)) out[k] = merge(out[k], v);
  return out;
};

const ordered = (obj, keys) => keys.map((k) => obj?.[k]);
const MONTH_KEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11', '12'];
const DAY_KEYS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'];
const COMPACT_MAGNITUDES = [1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18];
const RELATIVE_UNITS = ['year', 'quarter', 'month', 'week', 'day', 'hour', 'minute', 'second'];

function compactPatterns(formats) {
  const dec = formats?.decimalFormat ?? {};
  const other = COMPACT_MAGNITUDES.map((m) => dec[`${m}-count-other`]).map((p) => (p === undefined ? null : p));
  const one = COMPACT_MAGNITUDES.map((m) => dec[`${m}-count-one`]).map((p) => (p === undefined ? null : p));
  return { other, one: one.some((p, i) => p !== other[i]) ? one : null };
}

function relativeField(fields, unit) {
  const f = fields?.[unit];
  if (!f) return undefined;
  const pick = (obj, kind) => obj?.[`relativeTimePattern-count-${kind}`];
  const out = {
    m: f['relative-type--1'],
    z: f['relative-type-0'],
    q: f['relative-type-1'],
    p: pick(f['relativeTime-type-past'], 'other'),
    f: pick(f['relativeTime-type-future'], 'other'),
    p1: pick(f['relativeTime-type-past'], 'one'),
    f1: pick(f['relativeTime-type-future'], 'one'),
  };
  for (const k of Object.keys(out)) if (out[k] === undefined) delete out[k];
  return Object.keys(out).length ? out : undefined;
}

function pluralRules(core, type, lang) {
  const rules = core.supplemental?.[`plurals-type-${type}`]?.[lang];
  if (!rules) return undefined;
  return Object.entries(rules)
    .map(([count, rule]) => `${count.replace('pluralRule-count-', '')}: ${rule.replace(/\s*@.*$/, '')}`)
    .join('; ');
}

// CLDR carries a display name for every ISO code (~300 per locale, 13-16 KB). Only currencies that
// have a local symbol, or that people actually write out, keep a name; the rest fall back to the ISO
// code in currencyDisplay:'name' (documented in docs/LOCALES.md). Names are the difference between
// fitting the runtime's size budget and raising it.
const NAMED_CURRENCIES = new Set([
  'USD', 'EUR', 'GBP', 'JPY', 'CNY', 'CHF', 'CAD', 'AUD', 'INR', 'BRL', 'KRW', 'MXN', 'RUB',
  'SEK', 'NOK', 'DKK', 'PLN', 'ZAR', 'TRY', 'SGD', 'HKD', 'NZD', 'ILS', 'THB', 'UAH', 'CZK', 'HUF',
]);

function currencyTable(currencies) {
  const symbols = {};
  const names = {};
  for (const [code, entry] of Object.entries(currencies ?? {})) {
    const hasSymbol = !!entry.symbol && entry.symbol !== code;
    if (hasSymbol) symbols[code] = entry.symbol;
    if (!hasSymbol && !NAMED_CURRENCIES.has(code)) continue;
    const plural = entry['displayName-count-other'] || entry.displayName;
    const one = entry['displayName-count-one'];
    if (plural && one && one !== plural) names[code] = [one, plural];
    else if (plural) names[code] = plural;
  }
  return { symbols, names };
}

async function buildLocale(tag, core) {
  const lang = tag.split('-')[0];
  const region = tag === lang ? null : tag;
  const [datesLang, fieldsLang, numbersLang, currenciesLang] = await Promise.all([
    load('dates/ca-gregorian', lang),
    load('dates/dateFields', lang),
    load('numbers/numbers', lang),
    load('numbers/currencies', lang),
  ]);
  const [datesRegion, fieldsRegion, numbersRegion, currenciesRegion] = region
    ? await Promise.all([
        loadOptional('dates/ca-gregorian', region),
        loadOptional('dates/dateFields', region),
        loadOptional('numbers/numbers', region),
        loadOptional('numbers/currencies', region),
      ])
    : [null, null, null, null];
  const currencies = region ? merge(currenciesLang, currenciesRegion) : currenciesLang;

  const dates = region ? merge(datesLang?.main?.[lang], datesRegion?.main?.[region]) : datesLang?.main?.[lang];
  const fields = region ? merge(fieldsLang?.main?.[lang], fieldsRegion?.main?.[region]) : fieldsLang?.main?.[lang];
  const numbers = region ? merge(numbersLang?.main?.[lang], numbersRegion?.main?.[region]) : numbersLang?.main?.[lang];
  if (!dates || !numbers) throw new Error(`${tag}: CLDR data missing`);

  const cal = dates.dates.calendars.gregorian;
  const num = numbers.numbers;
  const sys = 'numberSystem-latn';
  const symbols = num[`symbols-${sys}`];
  const decimal = num[`decimalFormats-${sys}`]?.standard;
  const percent = num[`percentFormats-${sys}`]?.standard;
  const currency = num[`currencyFormats-${sys}`];
  const currencySource = currencies.main[region || lang] || currenciesLang.main[lang];
  const { symbols: cs, names: cn } = currencyTable(currencySource.numbers.currencies);

  const timeShort = cal.timeFormats?.short?.replace(/[^hHKk]/g, '') ?? 'h';
  const hourCycle = 'hHkK'.includes(...[...timeShort]) ? timeShort[0] : 'h';
  const longRel = Object.fromEntries(RELATIVE_UNITS.map((u) => [u, relativeField(fields.dates.fields, u)]).filter(([, v]) => v));
  const shortRel = {};
  for (const u of RELATIVE_UNITS) {
    const short = relativeField(fields.dates.fields, `${u}-short`);
    if (!short) continue;
    const delta = {};
    for (const [k, v] of Object.entries(short)) if (longRel[u]?.[k] !== v) delta[k] = v;
    if (Object.keys(delta).length) shortRel[u] = delta;
  }

  const compactShort = compactPatterns(num[`decimalFormats-${sys}`]?.short);
  const compactLong = compactPatterns(num[`decimalFormats-${sys}`]?.long);

  return {
    tag,
    hc: hourCycle === 'h' || hourCycle === 'K' ? 'h12' : 'h23',
    n: {
      s: [symbols.decimal, symbols.group, symbols.percentSign, symbols.minusSign, symbols.plusSign, symbols.nan, symbols.infinity],
      p: [decimal, percent, currency?.standard, currency?.accounting],
      g: Number(num.minimumGroupingDigits ?? 1) || 1,
      cs,
      cn,
      k: compactShort.other,
      k1: compactShort.one,
      kl: compactLong.other,
      kl1: compactLong.one,
    },
    d: {
      m: [
        ordered(cal.months.format.wide, MONTH_KEYS),
        ordered(cal.months.format.abbreviated, MONTH_KEYS),
        ordered(cal.months.format.narrow, MONTH_KEYS),
      ],
      w: [
        ordered(cal.days.format.wide, DAY_KEYS),
        ordered(cal.days.format.abbreviated, DAY_KEYS),
        ordered(cal.days.format.short ?? cal.days.format.abbreviated, DAY_KEYS),
        ordered(cal.days.format.narrow, DAY_KEYS),
      ],
      dp: [cal.dayPeriods.format.abbreviated.am, cal.dayPeriods.format.abbreviated.pm],
      e: [ordered(cal.eras.eraAbbr, ['0', '1']), ordered(cal.eras.eraNames, ['0', '1'])],
      ds: ordered(cal.dateFormats, ['full', 'long', 'medium', 'short']).map((f) => f?.replace(/[\u200e\u200f\u00a0]/g, (c) => (c === '\u00a0' ? ' ' : ''))),
      ts: ['full', 'long', 'medium', 'short'].map((k) => cal.timeFormats?.[k]?.replace(/[\u200e\u200f]/g, '')),
      dt: cal.dateTimeFormats?.short?.replace(/[\u200e\u200f]/g, '') ?? '{1}, {0}',
      // ICU joins the date and time with the `atTime` variant when the base pattern is a plain
      // "{1}, {0}" connector (en: "January 5, 2026 at 3:04 PM").
      dts: ['full', 'long', 'medium', 'short'].map((k) => {
        const atTime = cal['dateTimeFormats-atTime']?.standard?.[k];
        const plain = cal.dateTimeFormats?.[k] || cal.dateTimeFormats?.short || '{1}, {0}';
        const chosen = atTime && plain === '{1}, {0}' ? atTime : plain;
        return chosen.replace(/[\u200e\u200f]/g, '');
      }),
      af: Object.fromEntries(
        Object.entries(cal.dateTimeFormats?.availableFormats ?? {})
          .filter(([k]) => !k.includes('-alt-') && !/[Bb]/.test(k))
          .map(([k, v]) => [k, v.replace(/[\u200e\u200f]/g, '')]),
      ),
      r: longRel,
      rs: shortRel,
    },
    pl: {
      c: pluralRules(core, 'cardinal', lang),
      o: pluralRules(core, 'ordinal', lang),
    },
  };
}

const currencyData = await loadSupplemental('currencyData');
const currencyDigits = currencyData.supplemental.currencyData.fractions;
const fractions = { d: Number(currencyDigits.DEFAULT._digits) };
for (const [code, v] of Object.entries(currencyDigits)) {
  if (code === 'DEFAULT') continue;
  const digits = Number(v._digits);
  if (digits !== fractions.d) fractions[code] = digits;
}

const core = await loadSupplemental('plurals');
core.supplemental['plurals-type-ordinal'] = (await loadSupplemental('ordinals')).supplemental['plurals-type-ordinal'];

const locales = {};
for (const tag of LOCALES) locales[tag] = await buildLocale(tag, core);

const strip = (v) => JSON.parse(JSON.stringify(v, (k, x) => (x === null || x === undefined ? undefined : x)));
const body = strip({ v: `CLDR ${CLDR}`, def: LOCALES[0], fd: fractions, l: locales });
const json = JSON.stringify(body).replace(/,"/g, ',"');

const header = `// Generated by scripts/gen-locale-data.mjs from CLDR ${CLDR}. Do not edit by hand.
// Regenerate after changing the locale list: node scripts/gen-locale-data.mjs
// Locale keys are full BCP-47 tags; prelude/intl.js resolves a request to the best match.
`;
fs.mkdirSync(path.dirname(OUT), { recursive: true });
fs.writeFileSync(OUT, `${header}const RENDRIX_LOCALE_DATA = ${json};\n`);

const total = Buffer.byteLength(fs.readFileSync(OUT));
let acc = 0;
for (const tag of LOCALES) {
  const bytes = Buffer.byteLength(JSON.stringify(locales[tag]));
  acc += bytes;
  console.log(`${tag.padEnd(8)} ${String(bytes).padStart(6)} B`);
}
console.log(`${OUT}: ${total} B total (${acc} B locale payload + ${total - acc} B wrapper)`);
