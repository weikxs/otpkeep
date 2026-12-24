import { render } from "preact";
import { insideApp } from "./panel/api";
import { type MainApi, tauriMainApi } from "./main/api";
import { Root } from "./main/Root";
import { isMacPlatform } from "./shared/shortcut";
import "./shared/tokens.css";
import "./shared/tiles.css";
import "./shared/ring.css";
import "./shared/language.css";
import "./main/main.css";

const root = document.getElementById("app");
if (root) {
  // Outside the app the window shows made-up accounts, but only in development and the browser tests' build
  // (`--mode demo`): a release holds no demo data and shows nothing outside the app.
  const load: Promise<MainApi> | null = insideApp()
    ? tauriMainApi()
    : import.meta.env.DEV || import.meta.env.MODE === "demo"
      ? import("./main/demo").then(({ demoMain }) => demoMain())
      : null;
  void load?.then((api) =>
    render(<Root api={api} systemLanguage={navigator.language} isMac={isMacPlatform()} />, root),
  );
}
