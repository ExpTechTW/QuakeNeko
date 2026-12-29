import { ShareIntensityModal } from "@/map/ShareIntensityModal.tsx"
import { useActions, useWorkspace } from "@/state/provider.tsx"
import { ChannelDetailsModal } from "@/wave/ChannelDetailsModal.tsx"
import {
  ConfirmAutoPick,
  ConfirmCloseDesk,
  ConfirmDeleteAuto,
  ConfirmDiscard,
} from "./ConfirmModals.tsx"
import { ResponseImportModal } from "./ResponseImportModal.tsx"
import { SettingsModal } from "./SettingsModal.tsx"
import { ShareReportModal } from "./ShareReportModal.tsx"
import { TsunamiFailed } from "./TsunamiFailed.tsx"

/** The one open modal, from `workspace.modal`. */
export function Modals() {
  const modal = useWorkspace((state) => state.modal)
  const actions = useActions()
  if (!modal) {
    return null
  }
  switch (modal.kind) {
    case "settings":
      return <SettingsModal initialTab={modal.tab} />
    case "confirm":
      return <ConfirmDiscard then={modal.then} />
    case "confirm_autopick":
      return <ConfirmAutoPick manualCount={modal.manualCount} cmd={modal.cmd} />
    case "close_desk":
      return <ConfirmCloseDesk />
    case "delete_auto":
      return <ConfirmDeleteAuto event={modal.event} />
    case "share_report":
      return <ShareReportModal waitAutoId={modal.waitAutoId} />
    case "share_intensity":
      return (
        <ShareIntensityModal scale={modal.scale} t0={modal.t0} t1={modal.t1} />
      )
    case "channel_details":
      return (
        <ChannelDetailsModal
          nslc={modal.nslc}
          t0={modal.t0}
          t1={modal.t1}
          onClose={actions.closeModal}
        />
      )
    case "response_import":
      // Keyed by the files, so a queued drop gets a fresh dialog.
      return (
        <ResponseImportModal key={modal.paths.join("\n")} paths={modal.paths} />
      )
    case "tsunami_failed":
      return <TsunamiFailed reason={modal.reason} />
  }
}
