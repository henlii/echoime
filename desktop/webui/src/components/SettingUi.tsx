// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
import React, { useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";

export function SettingCard({
  title,
  subtitle,
  action,
  children,
}: {
  title?: string;
  subtitle?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="rounded-xl bg-white dark:bg-[#1E2128] border border-[#ECEEF2] dark:border-[#2B2F3A] overflow-hidden">
      {(title || action) && (
        <div className="flex items-center justify-between gap-4 px-5 py-3.5 border-b border-[#F1F3F6] dark:border-[#262A34]">
          <div className="min-w-0 flex-1">
            {title && (
              <h3 className="text-[14px] font-semibold text-[#111827] dark:text-[#F3F4F6]">
                {title}
              </h3>
            )}
            {subtitle && (
              <p className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF] mt-0.5 break-words leading-relaxed">
                {subtitle}
              </p>
            )}
          </div>
          {action && <div className="shrink-0 flex items-center gap-2">{action}</div>}
        </div>
      )}
      <div className="divide-y divide-[#F1F3F6] dark:divide-[#262A34]">
        {children}
      </div>
    </section>
  );
}

export function SettingRow({
  label,
  desc,
  children,
}: {
  label: string;
  desc?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 px-5 py-3.5">
      <div className="min-w-0 flex-1">
        <div className="text-[13.5px] font-medium text-[#111827] dark:text-[#F3F4F6]">
          {label}
        </div>
        {desc && (
          <div className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF] mt-0.5 leading-relaxed break-words">
            {desc}
          </div>
        )}
      </div>
      <div className="shrink-0 flex items-center gap-2">{children}</div>
    </div>
  );
}

export function ToggleSwitch({
  checked,
  onChange,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={`shrink-0 relative inline-flex h-[22px] w-[40px] items-center rounded-full transition-colors cursor-pointer ${
        checked
          ? "bg-[#2563EB] dark:bg-[#3B82F6]"
          : "bg-[#D1D5DB] dark:bg-[#374151]"
      }`}
    >
      <span
        className={`inline-block h-[18px] w-[18px] rounded-full bg-white shadow-sm transition-transform ${
          checked ? "translate-x-[20px]" : "translate-x-[2px]"
        }`}
      />
    </button>
  );
}

export function SelectInput({
  value,
  options,
  onChange,
  className = "",
}: {
  value: string;
  options: { value: string; label: string }[];
  onChange: (v: string) => void;
  className?: string;
}) {
  return (
    <select
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className={`shrink-0 h-8 rounded-lg px-2.5 text-[13px] bg-[#F5F6F8] dark:bg-[#262A34] text-[#111827] dark:text-[#F3F4F6] border border-[#E5E7EB] dark:border-[#343946] focus:outline-none focus:border-[#2563EB] cursor-pointer ${className}`}
    >
      {options.map((opt) => (
        <option key={opt.value} value={opt.value}>
          {opt.label}
        </option>
      ))}
    </select>
  );
}

export function TextInput({
  value,
  onChange,
  placeholder,
  type = "text",
  className = "",
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  type?: string;
  className?: string;
}) {
  return (
    <input
      type={type}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      placeholder={placeholder}
      className={`h-8.5 w-full rounded-lg px-3 text-[13px] bg-[#F5F6F8] dark:bg-[#262A34] text-[#111827] dark:text-[#F3F4F6] placeholder-[#9CA3AF] border border-[#E5E7EB] dark:border-[#343946] focus:outline-none focus:border-[#2563EB] ${className}`}
    />
  );
}

export function PillButton({
  children,
  onClick,
  variant = "secondary",
  disabled = false,
  className = "",
}: {
  children: React.ReactNode;
  onClick?: () => void;
  variant?: "primary" | "secondary" | "danger" | "ghost";
  disabled?: boolean;
  className?: string;
}) {
  const styles = {
    primary:
      "bg-[#2563EB] hover:bg-[#1D4ED8] text-white border-transparent dark:bg-[#3B82F6] dark:hover:bg-[#2563EB]",
    secondary:
      "bg-[#F3F4F6] hover:bg-[#E5E7EB] text-[#1F2937] border-[#E5E7EB] dark:bg-[#262A34] dark:hover:bg-[#303543] dark:text-[#E5E7EB] dark:border-[#343946]",
    danger:
      "bg-[#FEF2F2] hover:bg-[#FEE2E2] text-[#DC2626] border-[#FECACA] dark:bg-[#3B181B] dark:hover:bg-[#4C1D24] dark:text-[#F87171] dark:border-[#7F1D1D]",
    ghost:
      "bg-transparent hover:bg-[#F3F4F6] dark:hover:bg-[#262A34] text-[#4B5563] dark:text-[#9CA3AF] border-transparent",
  }[variant];
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`shrink-0 whitespace-nowrap inline-flex items-center justify-center gap-1.5 h-8 px-3.5 rounded-lg text-[13px] font-medium border transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed [&_svg]:shrink-0 ${styles} ${className}`}
    >
      {children}
    </button>
  );
}

export function SegmentedControl<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div className="shrink-0 inline-flex p-0.5 rounded-lg bg-[#F1F3F6] dark:bg-[#262A34] border border-[#E5E7EB] dark:border-[#343946]">
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange(opt.value)}
            className={`shrink-0 whitespace-nowrap px-3 py-1 rounded-md text-[12.5px] font-medium transition-colors cursor-pointer ${
              active
                ? "bg-white dark:bg-[#1E2128] text-[#2563EB] dark:text-[#60A5FA] shadow-xs"
                : "text-[#6B7280] dark:text-[#9CA3AF] hover:text-[#111827] dark:hover:text-[#F3F4F6]"
            }`}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

export function StatusBadge({
  ok,
  label,
}: {
  ok: boolean;
  label: string;
}) {
  return (
    <span
      className={`shrink-0 whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[12px] font-medium ${
        ok
          ? "bg-[#ECFDF5] text-[#059669] dark:bg-[#122D24] dark:text-[#34D399]"
          : "bg-[#F3F4F6] text-[#6B7280] dark:bg-[#262A34] dark:text-[#9CA3AF]"
      }`}
    >
      <span
        className={`w-1.5 h-1.5 rounded-full ${
          ok ? "bg-[#10B981]" : "bg-[#9CA3AF]"
        }`}
      />
      {label}
    </span>
  );
}

export function CollapsibleSection({
  title,
  subtitle,
  defaultOpen = false,
  children,
}: {
  title: string;
  subtitle?: string;
  defaultOpen?: boolean;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <section className="rounded-xl bg-white dark:bg-[#1E2128] border border-[#ECEEF2] dark:border-[#2B2F3A] overflow-hidden">
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className="w-full flex items-center justify-between gap-3 px-5 py-3.5 text-left hover:bg-[#FAFBFD] dark:hover:bg-[#242832] transition-colors cursor-pointer"
      >
        <div className="min-w-0 flex-1">
          <div className="text-[13.5px] font-medium text-[#111827] dark:text-[#F3F4F6]">
            {title}
          </div>
          {subtitle && (
            <div className="text-[12px] text-[#6B7280] dark:text-[#9CA3AF] mt-0.5 break-words">
              {subtitle}
            </div>
          )}
        </div>
        {open ? (
          <ChevronDown className="w-4 h-4 shrink-0 text-[#6B7280]" />
        ) : (
          <ChevronRight className="w-4 h-4 shrink-0 text-[#6B7280]" />
        )}
      </button>
      {open && (
        <div className="border-t border-[#F1F3F6] dark:border-[#262A34] divide-y divide-[#F1F3F6] dark:divide-[#262A34]">
          {children}
        </div>
      )}
    </section>
  );
}

const KEY_CODE_MAP: Record<string, string> = {
  Space: "space",
  Tab: "tab",
  Enter: "enter",
  Backquote: "grave",
  Minus: "minus",
  Equal: "equal",
  Comma: "comma",
  Period: "period",
  Slash: "slash",
  Semicolon: "semicolon",
  BracketLeft: "bracketleft",
  BracketRight: "bracketright",
  Backslash: "backslash",
  Quote: "quote",
};

function formatHotkeyLabel(spec: string): string {
  const s = spec.trim().toLowerCase();
  if (!s || s === "off" || s === "none") return "已关闭";
  return s
    .split("+")
    .map((p) => {
      if (p === "ctrl" || p === "control") return "Ctrl";
      if (p === "alt") return "Alt";
      if (p === "shift") return "Shift";
      if (p === "win" || p === "super" || p === "meta") return "Win";
      if (p === "grave") return "`";
      if (p === "minus") return "-";
      if (p === "equal") return "=";
      if (p === "comma") return ",";
      if (p === "period") return ".";
      if (p === "slash") return "/";
      if (p === "semicolon") return ";";
      if (p === "bracketleft") return "[";
      if (p === "bracketright") return "]";
      if (p === "backslash") return "\\";
      if (p === "quote") return "'";
      return p.toUpperCase();
    })
    .join(" + ");
}

function eventToHotkeySpec(e: React.KeyboardEvent): { spec?: string; error?: string } {
  const code = e.code;
  if (
    code === "ControlLeft" ||
    code === "ControlRight" ||
    code === "AltLeft" ||
    code === "AltRight" ||
    code === "ShiftLeft" ||
    code === "ShiftRight" ||
    code === "MetaLeft" ||
    code === "MetaRight"
  ) {
    return {};
  }
  let keyToken = "";
  let isFn = false;
  if (/^Key[A-Z]$/.test(code)) {
    keyToken = code.slice(3).toLowerCase();
  } else if (/^Digit[0-9]$/.test(code)) {
    keyToken = code.slice(5);
  } else if (/^F([1-9]|1[0-2])$/.test(code)) {
    keyToken = code.toLowerCase();
    isFn = true;
  } else if (KEY_CODE_MAP[code]) {
    keyToken = KEY_CODE_MAP[code];
  } else {
    return { error: "不支持此按键" };
  }
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("ctrl");
  if (e.altKey) mods.push("alt");
  if (e.shiftKey) mods.push("shift");
  if (e.metaKey) mods.push("win");
  if (mods.length === 0 && !isFn) {
    return { error: "请搭配 Ctrl / Alt / Shift 或使用 F1-F12" };
  }
  return { spec: [...mods, keyToken].join("+") };
}

export function HotkeyRecorder({
  value,
  onChange,
  defaultValue,
}: {
  value: string;
  onChange: (spec: string) => void;
  defaultValue?: string;
}) {
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState("");
  const isOff = !value || value === "off" || value === "none";

  return (
    <div className="flex items-center gap-2 shrink-0">
      {hint && <span className="text-[11.5px] text-[#DC2626] dark:text-[#F87171]">{hint}</span>}
      <button
        type="button"
        onClick={() => {
          setHint("");
          setRecording(true);
        }}
        onBlur={() => {
          setRecording(false);
          setHint("");
        }}
        onKeyDown={(e) => {
          if (!recording) return;
          e.preventDefault();
          e.stopPropagation();
          if (e.code === "Escape") {
            setRecording(false);
            setHint("");
            return;
          }
          if (e.code === "Backspace" || e.code === "Delete") {
            setRecording(false);
            setHint("");
            onChange("off");
            return;
          }
          const res = eventToHotkeySpec(e);
          if (res.error) {
            setHint(res.error);
            return;
          }
          if (res.spec) {
            setRecording(false);
            setHint("");
            onChange(res.spec);
          }
        }}
        className={`shrink-0 whitespace-nowrap min-w-[116px] h-8 px-3 rounded-lg text-[12.5px] font-medium border transition-colors cursor-pointer ${
          recording
            ? "bg-[#EFF6FF] dark:bg-[#1E293B] border-[#2563EB] text-[#2563EB] dark:text-[#60A5FA]"
            : isOff
            ? "bg-[#F5F6F8] dark:bg-[#242832] border-[#E5E7EB] dark:border-[#343946] text-[#9CA3AF]"
            : "bg-white dark:bg-[#1E2128] border-[#D1D5DB] dark:border-[#3A4050] text-[#111827] dark:text-[#F3F4F6] hover:border-[#2563EB]"
        }`}
      >
        {recording ? "请按下快捷键…" : formatHotkeyLabel(value)}
      </button>
      {!isOff && (
        <button
          type="button"
          onClick={() => onChange("off")}
          className="shrink-0 whitespace-nowrap text-[12px] text-[#6B7280] hover:text-[#DC2626] dark:hover:text-[#F87171] cursor-pointer"
        >
          关闭
        </button>
      )}
      {defaultValue && value !== defaultValue && (
        <button
          type="button"
          onClick={() => onChange(defaultValue)}
          className="shrink-0 whitespace-nowrap text-[12px] text-[#2563EB] dark:text-[#60A5FA] hover:underline cursor-pointer"
        >
          恢复默认
        </button>
      )}
    </div>
  );
}
