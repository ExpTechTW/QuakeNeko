import { useActions, useWorkspace } from "@/state/provider.tsx"
import { ChannelDetailsModal } from "@/wave/ChannelDetailsModal.tsx"
import {
  ConfirmAutoPick,
  ConfirmDeleteAuto,
  ConfirmDiscard,
} from "./ConfirmModals.tsx"
import { SettingsModal } from "./SettingsModal.tsx"
import { ShareReportModal } from "./ShareReportModal.tsx"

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
    case "shortcuts":
      return <SettingsModal initialTab="shortcuts" />
    case "confirm":
      return <ConfirmDiscard then={modal.then} />
    case "confirm_autopick":
      return <ConfirmAutoPick manualCount={modal.manualCount} cmd={modal.cmd} />
    case "delete_auto":
      return <ConfirmDeleteAuto event={modal.event} />
    case "share_report":
      return <ShareReportModal waitAutoId={modal.waitAutoId} />
    case "channel_details":
      return (
        <ChannelDetailsModal
          nslc={modal.nslc}
          t0={modal.t0}
          t1={modal.t1}
          onClose={actions.closeModal}
        />
      )
  }
}
