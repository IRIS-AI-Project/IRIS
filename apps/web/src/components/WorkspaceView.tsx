import { Activity, type ReactNode } from "react";

/** Keep drafts and scroll positions while suspending hidden screens' effects. */
export function WorkspaceView({ active, children }: { active: boolean; children: ReactNode }) {
  return <Activity mode={active ? "visible" : "hidden"}>
    <div className="workspace-view-slot" hidden={!active}>
      {children}
    </div>
  </Activity>;
}
