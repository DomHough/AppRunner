import { useLayoutEffect, useRef, type ReactNode } from "react";
import { IconButton } from "./ui";

export default function Modal({
  label,
  onClose,
  children,
  footer,
  large,
}: {
  /** Title of the dialog, and its accessible name. */
  label: string;
  /** Leave out while the dialog must stay open. */
  onClose?: () => void;
  children: ReactNode;
  footer?: ReactNode;
  large?: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const pressedOutside = useRef(false);
  useLayoutEffect(() => {
    const el = dialog.current!;
    const previous = document.activeElement;
    el.showModal();
    (
      el.querySelector<HTMLElement>(".ar-dialog-body :is(input, select, button:not([disabled]))") ??
      el.querySelector<HTMLElement>("button:not([disabled])")
    )?.focus();
    return () => {
      el.close();
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      className={`ar-dialog ${large ? "large" : ""}`.trim()}
      aria-label={label}
      onCancel={(e) => {
        e.preventDefault();
        onClose?.();
      }}
      onMouseDown={(e) => {
        pressedOutside.current = e.target === dialog.current;
      }}
      onClick={(e) => {
        // selecting text and letting go outside the dialog must not discard what was typed
        if (e.target === dialog.current && pressedOutside.current) onClose?.();
      }}
    >
      <div className="ar-dialog-head">
        <h2 className="heading">{label}</h2>
        {onClose && <IconButton label="Close" icon="close" className="large" onClick={onClose} />}
      </div>
      <div className="ar-dialog-body">{children}</div>
      {footer && <div className="ar-dialog-foot">{footer}</div>}
    </dialog>
  );
}
