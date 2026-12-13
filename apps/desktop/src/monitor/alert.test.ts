import { expect, it } from "vitest"

import { deliverAlert, TONE, type Notifier } from "./alert.ts"

const MESSAGE = {
  title: "M3.4 自動定位",
  body: "23.85°N 121.60°E · 深 12 km · 03:43:20",
}

function fakeNotifier(
  granted: boolean,
  answer: string
): Notifier & { sent: { title: string; body: string }[]; asked: number } {
  const sent: { title: string; body: string }[] = []
  const fake = {
    sent,
    asked: 0,
    isPermissionGranted: () => Promise.resolve(granted),
    requestPermission: () => {
      fake.asked += 1
      return Promise.resolve(answer)
    },
    sendNotification: (options: { title: string; body: string }) => {
      sent.push(options)
    },
  }
  return fake
}

it("toasts outside Tauri without touching the plugin", async () => {
  const notifier = fakeNotifier(true, "granted")
  expect(await deliverAlert(MESSAGE, false, notifier)).toBe("toast")
  expect(notifier.sent).toEqual([])
  expect(notifier.asked).toBe(0)
})

it("sends a system notification when permission is granted", async () => {
  const notifier = fakeNotifier(true, "denied")
  expect(await deliverAlert(MESSAGE, true, notifier)).toBe("system")
  expect(notifier.sent).toEqual([MESSAGE])
  expect(notifier.asked).toBe(0)
})

it("asks for permission once and uses the answer", async () => {
  const yes = fakeNotifier(false, "granted")
  expect(await deliverAlert(MESSAGE, true, yes)).toBe("system")
  expect(yes.asked).toBe(1)
  expect(yes.sent).toEqual([MESSAGE])

  const no = fakeNotifier(false, "denied")
  expect(await deliverAlert(MESSAGE, true, no)).toBe("toast")
  expect(no.asked).toBe(1)
  expect(no.sent).toEqual([])
})

it("falls back to the toast when the plugin fails", async () => {
  const broken: Notifier = {
    isPermissionGranted: () => Promise.reject(new Error("no plugin")),
    requestPermission: () => Promise.resolve("granted"),
    sendNotification: () => undefined,
  }
  expect(await deliverAlert(MESSAGE, true, broken)).toBe("toast")
})

it("keeps the tone short", () => {
  const end = Math.max(...TONE.map((beep) => beep.at + beep.length))
  expect(end).toBeLessThanOrEqual(0.5)
  expect(TONE.every((beep) => beep.hz >= 200 && beep.hz <= 2000)).toBe(true)
})
