import { createContext, type Context } from "react"

import type {
  AutoEventItem,
  EngineClient,
  EventCommand,
  MonitorSettings,
} from "@/engine/client.ts"
import type { Locale } from "@/i18n/index.ts"
import type { FrameStore } from "./frames.ts"
import type { KeyRegistry } from "./keys.ts"
import type { AppMode, LoadSignal, SessionStore } from "./provider.tsx"
import type { ConfirmAction, OpenAction, WorkspaceStore } from "./workspace.ts"

export interface LocaleState {
  locale: Locale
  setLocale: (locale: Locale) => void
  t: (key: string) => string
}

export interface EventActions {
  open: (action: OpenAction) => void
  run: (action: ConfirmAction) => void
  send: (action: ConfirmAction) => void
  command: (cmd: EventCommand) => void
  /** Returns to live mode, automatically exiting any opened event and restoring pre-event channels & span. */
  returnToLive: () => void
  sequence: (cmds: EventCommand[]) => Promise<void>
}

export interface MonitorState {
  settings: MonitorSettings
  setSettings: (settings: MonitorSettings) => void
  onAlert: (handler: (event: AutoEventItem) => void) => () => void
}

interface WorkspaceContexts {
  EngineContext: Context<EngineClient | null>
  SessionStoreContext: Context<SessionStore | null>
  StoreContext: Context<WorkspaceStore | null>
  FramesContext: Context<FrameStore | null>
  KeysContext: Context<KeyRegistry | null>
  LocaleContext: Context<LocaleState | null>
  EventActionsContext: Context<EventActions | null>
  NowContext: Context<(() => number) | null>
  LoadContext: Context<LoadSignal | null>
  ModeContext: Context<AppMode>
  MonitorContext: Context<MonitorState | null>
}

const HMR_KEY = "__QN_WORKSPACE_CONTEXTS__"

function createWorkspaceContexts(): WorkspaceContexts {
  return {
    EngineContext: createContext<EngineClient | null>(null),
    SessionStoreContext: createContext<SessionStore | null>(null),
    StoreContext: createContext<WorkspaceStore | null>(null),
    FramesContext: createContext<FrameStore | null>(null),
    KeysContext: createContext<KeyRegistry | null>(null),
    LocaleContext: createContext<LocaleState | null>(null),
    EventActionsContext: createContext<EventActions | null>(null),
    NowContext: createContext<(() => number) | null>(null),
    LoadContext: createContext<LoadSignal | null>(null),
    ModeContext: createContext<AppMode>("live"),
    MonitorContext: createContext<MonitorState | null>(null),
  }
}

function getWorkspaceContexts(): WorkspaceContexts {
  if (import.meta.env.DEV) {
    const bag = globalThis as Record<string, unknown>
    const existing = bag[HMR_KEY] as WorkspaceContexts | undefined
    if (existing) {
      return existing
    }
    const created = createWorkspaceContexts()
    bag[HMR_KEY] = created
    return created
  }
  return createWorkspaceContexts()
}

export const {
  EngineContext,
  SessionStoreContext,
  StoreContext,
  FramesContext,
  KeysContext,
  LocaleContext,
  EventActionsContext,
  NowContext,
  LoadContext,
  ModeContext,
  MonitorContext,
} = getWorkspaceContexts()
