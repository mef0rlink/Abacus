import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const SRC_ROOT = path.resolve(import.meta.dirname);

function readSrc(rel: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, rel), "utf8");
}

function collectSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectSourceFiles(full));
    } else if (entry.name.endsWith(".tsx") && !entry.name.includes(".test.")) {
      out.push(full);
    }
  }
  return out;
}

describe("theme, motion, CSP, layout, and IMP-003 contracts", () => {
  it("defines all three semantic themes in tokens.css", () => {
    const tokens = readSrc("theme/tokens.css");
    expect(tokens).toContain('[data-theme="system"]');
    expect(tokens).toContain("prefers-color-scheme: dark");
    expect(tokens).toContain('[data-theme="warm"]');
    expect(tokens).toContain('[data-theme="dark"]');
    expect(tokens).toContain("#faf6ee");
    expect(tokens).toContain("#0e141b");
    expect(tokens).toContain("#4fd1a5");
  });

  it("defines 220ms/180ms GPU motion with prefers-reduced-motion downgrade", () => {
    const motion = readSrc("theme/motion.css");
    expect(motion).toContain("220ms");
    expect(motion).toContain("180ms");
    expect(motion).toContain("prefers-reduced-motion: reduce");
    expect(motion).toContain("transform: none");
  });

  it("defines responsive breakpoints covering 1280x800, 1024x680, and 760x600", () => {
    const styles = readSrc("styles.css");
    expect(styles).toContain("width: 224px");
    expect(styles).toContain("@media (max-width: 1120px)");
    expect(styles).toContain("@media (max-width: 959px)");
    expect(styles).toContain("width: 68px");
    expect(styles).toContain("overflow-x: hidden");
  });

  it("implements IMP-003 high-visibility budget selection labels and checkmarks", () => {
    const quickEntry = readSrc("components/QuickEntryModal.tsx");
    expect(quickEntry).toContain("BoundedBudgetMultiSelect");
    const optionPickers = readSrc("components/OptionPickers.tsx");
    expect(optionPickers).toContain("budget-check-card-selected");
    expect(optionPickers).toContain("check-box-checked");
    expect(optionPickers).toContain('"已关联"');
    expect(optionPickers).toContain('"未关联"');
    expect(optionPickers).toContain("IconCheck");
  });

  it("keeps all TSX components free of inline style attributes and xmlns URLs", () => {
    const files = collectSourceFiles(SRC_ROOT);
    expect(files.length).toBeGreaterThan(5);
    for (const file of files) {
      const content = fs.readFileSync(file, "utf8");
      expect(content, `${file} must not contain inline style=`).not.toMatch(/\bstyle\s*=/);
      expect(content, `${file} must not contain xmlns=`).not.toContain("xmlns=");
    }
  });

  it("links overview savings card directly to funds and renders FundRecoveryDialog outside page-enter", () => {
    const overview = readSrc("pages/OverviewPage.tsx");
    expect(overview).toContain('onNavigate("funds")');
    expect(overview).toContain("当前储蓄总额");

    const app = readSrc("App.tsx");
    expect(app).toContain("<FundRecoveryDialog");
    const fundsPage = readSrc("pages/FundsPage.tsx");
    expect(fundsPage).not.toContain("FundRecoveryDialog");
  });

  it("enforces Window 0 CSS and modal contracts (W05, W11, W19, W23, W24)", () => {
    // W19: page-enter releases transform after animation, and page dialogs sit outside page-enter
    const motion = readSrc("theme/motion.css");
    expect(motion).toContain("backwards;");
    expect(motion).not.toContain("translateY(0)");

    const budgets = readSrc("pages/BudgetsPage.tsx");
    const categories = readSrc("pages/CategoriesPage.tsx");
    expect(budgets.indexOf("</section>")).toBeLessThan(budgets.indexOf("<OverdraftConfirmDialog"));
    expect(categories.indexOf("</section>")).toBeLessThan(categories.indexOf("del-cat-title"));

    // W23: long unbroken note text wraps without overlapping amount
    const styles = readSrc("styles.css");
    expect(styles).toContain("overflow-wrap: anywhere;");
    expect(styles).toContain("word-break: break-word;");

    // W24: menu toggle specificity hides toggle on wide viewports
    expect(styles).toContain(".icon-btn.sidebar-menu-toggle");

    // W11: quick entry date input enforces max={maxDate} and min={minDate}
    const qe = readSrc("components/QuickEntryModal.tsx");
    expect(qe).toContain("max={maxDate}");
    expect(qe).toContain("min={minDate}");

    // W05: submit guards present in BudgetsPage and CategoriesPage
    expect(budgets).toContain("if (submitting) return;");
    expect(categories).toContain("if (!submitting)");
  });

  it("enforces P5 Review contracts (no silent overdraft auto-confirm, archived pool filter, transfer labels)", () => {
    const extendDialog = readSrc("components/BudgetExtendDialog.tsx");
    expect(extendDialog).toContain("<OverdraftConfirmDialog");
    expect(extendDialog).not.toMatch(/commitPlan\([^)]*prepared\.requires_confirmation/);

    const editModal = readSrc("components/TransactionEditModal.tsx");
    expect(editModal).not.toMatch(/commitPlan\([^)]*prepared\.requires_confirmation/);

    const impactDialog = readSrc("components/ImpactConfirmDialog.tsx");
    expect(impactDialog).not.toMatch(/commitPlan\([^)]*prepared\.requires_confirmation/);

    const fundsPage = readSrc("pages/FundsPage.tsx");
    expect(fundsPage).toContain("includeArchived={false}");
    expect(fundsPage).toContain('"归档结转"');
    expect(fundsPage).toContain('"延期追回"');
    const optionPickers = readSrc("components/OptionPickers.tsx");
    expect(optionPickers).toContain("if (!includeArchived && p.is_archived) continue;");
  });
});
