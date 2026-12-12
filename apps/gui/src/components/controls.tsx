import { type ReactNode, useEffect, useRef, useState } from "react";
import type { Key } from "../i18n";
import { Help } from "./Help";

interface SliderProps {
  label: string;
  help?: Key;
  min: number;
  max: number;
  step?: number;
  value: number;
  disabled?: boolean;
  /** Shown next to the label, e.g. "45 W". */
  display: (value: number) => string;
  /** What each end of the track stands for. */
  ends?: [ReactNode, ReactNode];
  /** Extra text below the slider: the current reading or a hint, also while dragging. */
  note?: ReactNode | ((value: number) => ReactNode);
  /** Called while dragging, for the label. */
  onInput?: (value: number) => void;
  /** Called once the value settles: pointer released or 600 ms after the last key. */
  onCommit: (value: number) => void;
}

const KEY_DELAY_MS = 600;

/** A range input that applies when released, not on every pixel of a drag. */
export function Slider({ label, help, min, max, step = 1, value, disabled, display, ends, note, onInput, onCommit }: SliderProps) {
  const [local, setLocal] = useState(value);
  const dragging = useRef(false);
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => {
    if (!dragging.current && timer.current === undefined) setLocal(value);
  }, [value]);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const commit = (next: number) => {
    window.clearTimeout(timer.current);
    timer.current = undefined;
    dragging.current = false;
    if (next !== value) onCommit(next);
  };

  return (
    <div className="slider">
      <div className="slider-head">
        <span>
          {label}
          {help && <Help topic={help} />}
        </span>
        <strong className="num">{display(local)}</strong>
      </div>
      <input
        type="range"
        aria-label={label}
        min={min}
        max={max}
        step={step}
        value={Math.min(max, Math.max(min, local))}
        disabled={disabled}
        onPointerDown={() => {
          dragging.current = true;
        }}
        onChange={(e) => {
          const next = Number(e.target.value);
          setLocal(next);
          onInput?.(next);
          if (!dragging.current) {
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => commit(next), KEY_DELAY_MS);
          }
        }}
        onPointerUp={(e) => commit(Number((e.target as HTMLInputElement).value))}
        onPointerCancel={(e) => commit(Number((e.target as HTMLInputElement).value))}
      />
      {ends && (
        <div className="slider-ends num">
          <span>{ends[0]}</span>
          <span>{ends[1]}</span>
        </div>
      )}
      {note && <div className="slider-note">{typeof note === "function" ? note(local) : note}</div>}
    </div>
  );
}

interface ChoiceProps<T extends string> {
  label: string;
  help?: Key;
  value: T;
  options: { value: T; label: string }[];
  disabled?: boolean;
  onChange: (value: T) => void;
}

/** A small segmented choice, for settings with two or three states. */
export function Choice<T extends string>({ label, help, value, options, disabled, onChange }: ChoiceProps<T>) {
  return (
    <div className="choice">
      <span>
        {label}
        {help && <Help topic={help} />}
      </span>
      <div className="segmented" role="radiogroup" aria-label={label}>
        {options.map((option) => (
          <button
            key={option.value}
            role="radio"
            aria-checked={value === option.value}
            className={value === option.value ? "active" : ""}
            disabled={disabled}
            onClick={() => value !== option.value && onChange(option.value)}
          >
            {option.label}
          </button>
        ))}
      </div>
    </div>
  );
}

/** A labelled on/off switch. */
export function Switch({ label, help, checked, disabled, onChange }: {
  label: string;
  help?: Key;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label className="switch">
      <input type="checkbox" role="switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span className="track" aria-hidden="true" />
      {label}
      {help && <Help topic={help} />}
    </label>
  );
}
