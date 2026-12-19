/**
 * `template` with each `{name}` replaced by `values[name]` (empty when
 * missing). Apart from the dictionaries (`./index.ts`), so modules the
 * Node-side tests load (src/engine/client.ts and what it imports) can
 * format text without loading the locale JSON.
 */
export function fill(template: string, values: Record<string, string>): string {
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (_match, key: string) => {
    return values[key] ?? ""
  })
}
