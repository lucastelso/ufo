import { useEffect, useId, useRef, useState } from "react";
import { type Key, t } from "../i18n";

const WIDTH = 320;

/** A "?" next to a concept: hover, focus or click shows the explanation; Esc closes it. */
export function Help({ topic }: { topic: Key }) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [position, setPosition] = useState({ top: 0, left: 0 });

  useEffect(() => {
    if (!open) return;
    const rect = button.current?.getBoundingClientRect();
    if (rect) {
      const left = Math.min(Math.max(8, rect.left + rect.width / 2 - WIDTH / 2), window.innerWidth - WIDTH - 8);
      setPosition({ top: rect.bottom + 6, left });
    }
    const close = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpen(false);
        setPinned(false);
      }
    };
    const outside = (event: MouseEvent) => {
      if (event.target !== button.current) {
        setOpen(false);
        setPinned(false);
      }
    };
    window.addEventListener("keydown", close);
    window.addEventListener("mousedown", outside);
    window.addEventListener("scroll", outside as unknown as EventListener, true);
    return () => {
      window.removeEventListener("keydown", close);
      window.removeEventListener("mousedown", outside);
      window.removeEventListener("scroll", outside as unknown as EventListener, true);
    };
  }, [open]);

  return (
    <span className="help">
      <button
        ref={button}
        type="button"
        className="help-button"
        aria-label={t("help.label")}
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onClick={() => {
          setPinned(!pinned);
          setOpen(!pinned);
        }}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => pinned || setOpen(false)}
        onFocus={() => setOpen(true)}
        onBlur={() => pinned || setOpen(false)}
      >
        ?
      </button>
      {open && (
        <span role="tooltip" id={id} className="help-pop" style={{ top: position.top, left: position.left, width: WIDTH }}>
          {t(topic)}
        </span>
      )}
    </span>
  );
}
