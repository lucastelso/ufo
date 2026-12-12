import { t } from "../i18n";
import { Switch } from "./controls";

export interface Remember {
  /** `null` when the daemon is too old to remember modes. */
  remember: boolean | null;
  onRemember: (value: boolean) => void;
}

/** The user's permission to bring the last mode back after a restart. */
export function RememberMode({ remember, onRemember, disabled }: Remember & { disabled?: boolean }) {
  if (remember == null) return null;
  return <Switch label={t("remember.label")} help="help.remember" checked={remember} disabled={disabled} onChange={onRemember} />;
}
