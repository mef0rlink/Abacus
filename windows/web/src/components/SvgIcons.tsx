interface IconProps {
  className?: string;
}

export function BrandLogo({ className }: IconProps) {
  return (
    <svg class={className ?? "brand-logo"} viewBox="0 0 28 28" aria-hidden="true">
      <rect x="3" y="5" width="14" height="14" rx="4" fill="none" stroke="currentColor" stroke-width="2.4" />
      <rect x="11" y="9" width="14" height="14" rx="4" fill="none" stroke="currentColor" stroke-width="2.4" opacity="0.72" />
    </svg>
  );
}

export function IconOverview({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <rect x="3" y="3" width="6" height="6" rx="1.5" />
      <rect x="11" y="3" width="6" height="6" rx="1.5" />
      <rect x="3" y="11" width="6" height="6" rx="1.5" />
      <rect x="11" y="11" width="6" height="6" rx="1.5" />
    </svg>
  );
}

export function IconLedger({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M4 5h12M4 10h12M4 15h8" stroke-linecap="round" />
    </svg>
  );
}

export function IconBudget({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <rect x="3" y="4" width="14" height="12" rx="2" />
      <path d="M3 8h14" />
      <path d="M7 12h4" stroke-linecap="round" />
    </svg>
  );
}

export function IconCategory({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M3.5 10.2V4.5a1 1 0 0 1 1-1h5.7l6.3 6.3a1 1 0 0 1 0 1.4l-5.3 5.3a1 1 0 0 1-1.4 0L3.5 10.2Z" />
      <circle cx="7.2" cy="7.2" r="1.2" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function IconPlus({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
      <path d="M10 4v12M4 10h12" stroke-linecap="round" />
    </svg>
  );
}

export function IconLock({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <rect x="4" y="9" width="12" height="8" rx="2" />
      <path d="M7 9V6.5a3 3 0 0 1 6 0V9" />
    </svg>
  );
}

export function IconCheck({ className }: IconProps) {
  return (
    <svg class={className ?? "icon-sm"} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" aria-hidden="true">
      <path d="M3.2 8.4 6.5 11.7 12.8 4.8" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

export function IconClose({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.9" aria-hidden="true">
      <path d="M5 5l10 10M15 5 5 15" stroke-linecap="round" />
    </svg>
  );
}

export function IconWarning({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
      <path d="M10 3 2.8 16h14.4L10 3Z" stroke-linejoin="round" />
      <path d="M10 8v4" stroke-linecap="round" />
      <circle cx="10" cy="14" r="0.8" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function IconMenu({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
      <path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13" stroke-linecap="round" />
    </svg>
  );
}

export function IconFunds({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M3 14.5h14M4.5 11.5v3M8.2 8.5v6M11.8 6.5v8M15.5 4.5v10" stroke-linecap="round" />
    </svg>
  );
}

export function IconTransfer({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M4 7h11m0 0-3-3m3 3-3 3M16 13H5m0 0 3-3m-3 3 3 3" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

export function IconStatistics({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M3 16h14" stroke-linecap="round" />
      <path d="M4.5 13 8.2 9.2l3 2.6L15.5 6" stroke-linecap="round" stroke-linejoin="round" />
      <circle cx="8.2" cy="9.2" r="1" fill="currentColor" stroke="none" />
      <circle cx="15.5" cy="6" r="1" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function IconTrash({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M4 6h12M8 6V4h4v2M6 6l.8 10h6.4L14 6" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

export function IconEdit({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M12.5 4.2 15.8 7.5 7.2 16H4v-3.2l8.5-8.6Z" stroke-linejoin="round" />
    </svg>
  );
}

export function IconSearch({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <circle cx="9" cy="9" r="5" />
      <path d="m13 13 3.5 3.5" stroke-linecap="round" />
    </svg>
  );
}

export function IconSettings({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <circle cx="10" cy="10" r="3" />
      <path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4" stroke-linecap="round" />
    </svg>
  );
}

export function IconShield({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M10 2.6 4 5v4.5c0 4 2.5 6.8 6 7.9 3.5-1.1 6-3.9 6-7.9V5l-6-2.4Z" stroke-linejoin="round" />
      <path d="m7.2 10.1 2 2 3.8-3.8" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

export function IconRecurring({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M4.5 9.5A5.5 5.5 0 0 1 14 5.8l1.5 1.5" stroke-linecap="round" stroke-linejoin="round" />
      <path d="M15.5 4.2v3.1h-3.1" stroke-linecap="round" stroke-linejoin="round" />
      <path d="M15.5 10.5A5.5 5.5 0 0 1 6 14.2l-1.5-1.5" stroke-linecap="round" stroke-linejoin="round" />
      <path d="M4.5 15.8v-3.1h3.1" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

export function IconBell({ className }: IconProps) {
  return (
    <svg class={className ?? "icon"} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
      <path d="M10 3a4 4 0 0 0-4 4v2.6c0 .9-.3 1.7-.9 2.4L4 13.5h12l-1.1-1.5a3.7 3.7 0 0 1-.9-2.4V7a4 4 0 0 0-4-4Z" stroke-linejoin="round" />
      <path d="M8.3 15.5a1.8 1.8 0 0 0 3.4 0" stroke-linecap="round" />
    </svg>
  );
}
