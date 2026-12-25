import { render } from "preact";
import "./theme/tokens.css";
import "./theme/motion.css";
import "./styles.css";
import { App } from "./App";
import { isQuickEntryWindowUrl, QuickEntryWindowApp } from "./QuickEntryWindowApp";

const root = document.getElementById("app");
if (root) {
  const isQuick =
    typeof window !== "undefined" && isQuickEntryWindowUrl(window.location.search);
  render(isQuick ? <QuickEntryWindowApp /> : <App />, root);
}
