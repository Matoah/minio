import { useCallback, useEffect, useRef, useState } from 'react';
import type { CheckItem, ServiceState, ValidationReport } from '../types';
import { STATE_LABELS, STATE_TONE } from '../lib/format';

export function StatusDot({ state }: { state: ServiceState }) {
  return <span className={`status-dot ${STATE_TONE[state]}`} aria-hidden="true" />;
}

export function StateBadge({ state }: { state: ServiceState }) {
  return (
    <span className={`badge ${STATE_TONE[state]}`} data-testid="state-badge">
      <StatusDot state={state} />
      {STATE_LABELS[state]}
    </span>
  );
}

export function Modal({
  title,
  children,
  footer,
  onClose,
  wide,
  testId,
}: {
  title: string;
  children: React.ReactNode;
  footer?: React.ReactNode;
  onClose: () => void;
  wide?: boolean;
  testId?: string;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className={`modal ${wide ? 'wide' : ''}`}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        data-testid={testId}
      >
        <div className="modal-header">{title}</div>
        <div className="modal-body">{children}</div>
        {footer && <div className="modal-footer">{footer}</div>}
      </div>
    </div>
  );
}

export function ConfirmDialog({
  title,
  children,
  confirmLabel = '确认',
  cancelLabel = '取消',
  danger,
  busy,
  onConfirm,
  onCancel,
  testId = 'confirm-dialog',
}: {
  title: string;
  children: React.ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  testId?: string;
}) {
  return (
    <Modal
      title={title}
      onClose={onCancel}
      testId={testId}
      footer={
        <>
          <button className="btn" onClick={onCancel} disabled={busy}>
            {cancelLabel}
          </button>
          <button
            className={`btn ${danger ? 'danger' : 'primary'}`}
            onClick={onConfirm}
            disabled={busy}
            data-testid={`${testId}-confirm`}
          >
            {busy && <span className="spinner" />}
            {confirmLabel}
          </button>
        </>
      }
    >
      {children}
    </Modal>
  );
}

export function CheckList({ checks }: { checks: CheckItem[] }) {
  if (checks.length === 0) return null;
  return (
    <div className="check-list" data-testid="check-list">
      {checks.map((c) => (
        <div key={c.id} className={`check-item ${c.severity}`} data-testid={`check-${c.id}`}>
          <span className="check-icon" aria-hidden="true">
            {c.severity === 'ok' ? '✓' : c.severity === 'warning' ? '!' : '✕'}
          </span>
          <div>
            <div>
              <strong>{c.label}</strong>：{c.message}
            </div>
            {c.suggestion && <div className="check-suggestion">建议：{c.suggestion}</div>}
          </div>
        </div>
      ))}
    </div>
  );
}

export function ValidationSummary({
  report,
  title = '配置校验',
  onAllowCreate,
  creating,
}: {
  report: ValidationReport;
  title?: string;
  onAllowCreate?: () => void;
  creating?: boolean;
}) {
  return (
    <div data-testid="validation-summary">
      <div className="form-label" style={{ marginBottom: 6 }}>
        {title}
      </div>
      <CheckList checks={report.checks} />
      {report.canCreateDataDir && onAllowCreate && (
        <div className="alert warning" style={{ marginTop: 8 }}>
          <div>
            <div>数据目录尚不存在，是否确认创建？</div>
            <div style={{ marginTop: 6 }}>
              <button
                className="btn small primary"
                onClick={onAllowCreate}
                disabled={creating}
                data-testid="confirm-create-dir"
              >
                {creating ? '处理中…' : '确认创建数据目录并继续'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function ToastStack({
  toasts,
  onDismiss,
}: {
  toasts: { id: number; kind: 'info' | 'error' | 'success'; text: string }[];
  onDismiss: (id: number) => void;
}) {
  return (
    <div className="toast-stack" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast ${t.kind}`} data-testid="toast" onClick={() => onDismiss(t.id)}>
          {t.text}
        </div>
      ))}
    </div>
  );
}

export function useToasts() {
  const [toasts, setToasts] = useState<{ id: number; kind: 'info' | 'error' | 'success'; text: string }[]>([]);
  const nextId = useRef(1);
  const push = useCallback((kind: 'info' | 'error' | 'success', text: string) => {
    const id = nextId.current++;
    setToasts((prev) => [...prev, { id, kind, text }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 6000);
  }, []);
  const dismiss = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);
  return { toasts, push, dismiss };
}

export function CopyButton({ text, label = '复制' }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      className="btn small ghost"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
        } catch {
          // Fallback for environments without clipboard permission
          const ta = document.createElement('textarea');
          ta.value = text;
          document.body.appendChild(ta);
          ta.select();
          try {
            document.execCommand('copy');
          } catch {
            /* ignore */
          }
          document.body.removeChild(ta);
        }
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1500);
      }}
      data-testid="copy-button"
    >
      {copied ? '已复制' : label}
    </button>
  );
}
