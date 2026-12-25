import type { OverdraftWarningDto } from "../ipc/types";
import { formatYuan } from "../utils/format";
import { IconWarning } from "./SvgIcons";

interface OverdraftConfirmDialogProps {
  warnings: OverdraftWarningDto[];
  submitting: boolean;
  errorMessage: string | null;
  onCancel: () => void;
  onConfirm: () => void;
}

export function OverdraftConfirmDialog({
  warnings,
  submitting,
  errorMessage,
  onCancel,
  onConfirm,
}: OverdraftConfirmDialogProps) {
  return (
    <div class="modal-backdrop modal-backdrop-top" role="dialog" aria-modal="true" aria-labelledby="overdraft-title">
      <div class="modal-card modal-card-narrow modal-enter">
        <div class="modal-header">
          <div class="row-gap">
            <span class="warning-icon-badge">
              <IconWarning />
            </span>
            <h2 id="overdraft-title" class="modal-title">预算超支确认</h2>
          </div>
        </div>
        <p class="muted-text">
          本次操作将使以下预算出现负余额。确认保存后，预算将保留真实负余额并持续提示超支。
        </p>
        <div class="warning-list">
          {warnings.map((w) => (
            <div key={w.budget_id} class="warning-item">
              <div class="warning-item-title">{w.budget_name}</div>
              <div class="warning-metrics">
                <span>操作前：{formatYuan(w.balance_before_cents)}</span>
                <span>本次扣减：{formatYuan(w.deducted_amount_cents)}</span>
                <span class="text-danger">操作后：{formatYuan(w.balance_after_cents)}</span>
                <span class="text-danger">超支：{formatYuan(w.overdraft_amount_cents)}</span>
              </div>
            </div>
          ))}
        </div>
        {errorMessage && <div class="alert alert-danger">{errorMessage}</div>}
        <div class="modal-footer">
          <button type="button" class="btn btn-secondary" onClick={onCancel} disabled={submitting}>
            返回修改
          </button>
          <button type="button" class="btn btn-danger" onClick={onConfirm} disabled={submitting}>
            {submitting ? "保存中…" : "确认超支并保存"}
          </button>
        </div>
      </div>
    </div>
  );
}
