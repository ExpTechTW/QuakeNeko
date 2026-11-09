import en from "./locales/en.json"
import ja from "./locales/ja.json"
import zhCN from "./locales/zh-CN.json"
import zhTW from "./locales/zh-TW.json"

export const LOCALES = ["zh-TW", "zh-CN", "en", "ja"] as const

export type Locale = (typeof LOCALES)[number]

const DICTS: Record<Locale, Record<string, string>> = {
  "zh-TW": zhTW,
  "zh-CN": zhCN,
  en,
  ja,
}

export function isLocale(value: string | null | undefined): value is Locale {
  return value != null && (LOCALES as readonly string[]).includes(value)
}

export function translate(locale: Locale, key: string): string {
  return DICTS[locale][key] ?? key
}

export function fill(
  template: string,
  values: Record<string, string>
): string {
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (_match, key: string) => {
    return values[key] ?? ""
  })
}

export function localeKeys(locale: Locale): string[] {
  return Object.keys(DICTS[locale]).sort()
}

const LOCALE_KEY = "locale"

export function readLocale(): Locale {
  const stored = localStorage.getItem(LOCALE_KEY)
  if (isLocale(stored)) {
    return stored
  }
  return "zh-TW"
}

export function writeLocale(locale: Locale): void {
  localStorage.setItem(LOCALE_KEY, locale)
}
