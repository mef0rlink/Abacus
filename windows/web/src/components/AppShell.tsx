import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";

import type { RouteId, ThemeMode } from "../ipc/types";
import {
  BrandLogo,
  IconBudget,
  IconCategory,
  IconFunds,
  IconLedger,
  IconLock,
  IconMenu,
  IconOverview,
  IconPlus,
  IconRecurring,
  IconSettings,
  IconStatistics,
  IconTrash,
} from "./SvgIcons";

interface AppShellProps {
  route: RouteId;
  theme: ThemeMode;
  today: string;
  onNavigate: (route: RouteId) => void;
  onOpenQuickEntry: () => void;
  onThemeChange: (theme: ThemeMode) => void;
  onLock: () => void;
  children: ComponentChildren;
}

const NAV_ITEMS: { id: RouteId; label: string }[] = [
  { id: "overview", label: "总览" },
  { id: "ledger", label: "流水" },
  { id: "budgets", label: "预算" },
  { id: "funds", label: "储蓄与资金" },
  { id: "statistics", label: "统计" },
  { id: "categories", label: "分类" },
  { id: "recurring", label: "周期支出" },
  { id: "trash", label: "最近删除" },
  { id: "settings", label: "设置" },
];

function renderNavIcon(id: RouteId) {
  switch (id) {
    case "overview":
      return <IconOverview />;
    case "ledger":
      return <IconLedger />;
    case "budgets":
      return <IconBudget />;
    case "funds":
      return <IconFunds />;
    case "statistics":
      return <IconStatistics />;
    case "categories":
      return <IconCategory />;
    case "recurring":
      return <IconRecurring />;
    case "trash":
      return <IconTrash />;
    case "settings":
      return <IconSettings />;
  }
}

export function AppShell({
  route,
  theme,
  today,
  onNavigate,
  onOpenQuickEntry,
  onThemeChange,
  onLock,
  children,
}: AppShellProps) {
  const [drawerOpen, setDrawerOpen] = useState(false);

  function handleNav(id: RouteId): void {
    setDrawerOpen(false);
    onNavigate(id);
  }

  return (
    <div class="app-layout">
      {drawerOpen && (
        <div
          class="drawer-scrim"
          aria-hidden="true"
          onClick={() => setDrawerOpen(false)}
        />
      )}

      <aside class={drawerOpen ? "sidebar sidebar-drawer-open" : "sidebar"} aria-label="主导航">
        <div class="sidebar-brand">
          <BrandLogo />
          <div class="sidebar-brand-text">
            <span class="brand-name">Abacus</span>
            <span class="brand-sub">离线记账 · CNY</span>
          </div>
          <button
            type="button"
            class="icon-btn sidebar-menu-toggle"
            aria-label="展开或收起导航"
            onClick={() => setDrawerOpen((v) => !v)}
          >
            <IconMenu />
          </button>
        </div>

        <button
          type="button"
          class="btn btn-primary sidebar-cta"
          onClick={() => {
            setDrawerOpen(false);
            onOpenQuickEntry();
          }}
        >
          <IconPlus className="icon-sm" />
          <span class="nav-label">记一笔</span>
          <span class="shortcut-hint">Ctrl+K</span>
        </button>

        <nav class="nav-list">
          {NAV_ITEMS.map((item) => {
            const active = route === item.id;
            return (
              <button
                key={item.id}
                type="button"
                aria-current={active ? "page" : undefined}
                class={active ? "nav-item nav-item-active" : "nav-item"}
                onClick={() => handleNav(item.id)}
                title={item.label}
              >
                {renderNavIcon(item.id)}
                <span class="nav-label">{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div class="sidebar-footer">
          <div class="theme-switcher">
            <span class="theme-switcher-label">主题</span>
            <select
              class="input input-compact"
              aria-label="选择主题"
              value={theme}
              onChange={(e) =>
                onThemeChange((e.currentTarget as HTMLSelectElement).value as ThemeMode)
              }
            >
              <option value="system">跟随系统</option>
              <option value="warm">温暖记账本</option>
              <option value="dark">深色面板</option>
            </select>
          </div>

          <button type="button" class="nav-item" onClick={onLock} title="立即锁定">
            <IconLock />
            <span class="nav-label">锁定账本</span>
          </button>
          {today && <div class="sidebar-date">{today}</div>}
        </div>
      </aside>

      <main class="main-stage">
        <div class="main-content">{children}</div>
      </main>
    </div>
  );
}
