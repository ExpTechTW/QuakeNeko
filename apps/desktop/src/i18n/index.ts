import en from "./locales/en.json"
import ja from "./locales/ja.json"
import ko from "./locales/ko.json"
import zhCN from "./locales/zh-CN.json"
import zhTW from "./locales/zh-TW.json"

export const LOCALES = ["zh-TW", "zh-CN", "en", "ja", "ko"] as const

export type Locale = (typeof LOCALES)[number]

const DICTS: Record<Locale, Record<string, string>> = {
  "zh-TW": zhTW,
  "zh-CN": zhCN,
  en,
  ja,
  ko,
}

export function isLocale(value: string | null | undefined): value is Locale {
  return value != null && (LOCALES as readonly string[]).includes(value)
}

export function translate(locale: Locale, key: string): string {
  return DICTS[locale][key] ?? key
}

export { fill } from "./fill.ts"

export function localeKeys(locale: Locale): string[] {
  return Object.keys(DICTS[locale]).sort()
}
