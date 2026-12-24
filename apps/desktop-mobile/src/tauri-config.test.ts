// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

interface TauriConfig {
  app: { security: { csp: string; freezePrototype: boolean }; macOSPrivateApi?: boolean };
}

const config = JSON.parse(
  readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
) as TauriConfig;

describe("tauri.conf.json security settings", () => {
  it("keeps freezePrototype off, because it breaks every IPC call on iOS (BUG-001)", () => {
    expect(config.app.security.freezePrototype).toBe(false);
  });

  it("keeps a strict content security policy", () => {
    const csp = config.app.security.csp;

    expect(csp).toContain("default-src 'self'");
    expect(csp).toContain("script-src 'self'");
    expect(csp).toContain("object-src 'none'");
    expect(csp).not.toContain("unsafe-inline");
    expect(csp).not.toContain("unsafe-eval");
    expect(csp).not.toMatch(/https?:\/\/(?!ipc\.localhost)/);
  });
});

interface WindowConfig {
  label: string;
  url?: string;
  visible?: boolean;
  create?: boolean;
  decorations?: boolean;
  incognito?: boolean;
}

function windowsFor(os: string): WindowConfig[] {
  const raw = readFileSync(new URL(`../src-tauri/tauri.${os}.conf.json`, import.meta.url), "utf8");
  return (JSON.parse(raw) as { app: { windows: WindowConfig[] } }).app.windows;
}

describe("macOS private API", () => {
  it("stays off: no window is transparent since the menu is drawn by the system", () => {
    expect(config.app.macOSPrivateApi ?? false).toBe(false);
  });
});

describe("desktop window settings", () => {
  const macos = windowsFor("macos");

  it("starts in the menu bar: only the search panel is configured, hidden, and the app makes it when asked", () => {
    expect(macos.map((w) => w.label)).toEqual(["search"]);
    expect(macos.every((w) => w.visible === false)).toBe(true);
    expect(macos.every((w) => w.create === false)).toBe(true);
  });

  it("keeps no website data, so WebKit's networking helper ends with the last window", () => {
    expect(macos.every((w) => w.incognito === true)).toBe(true);
  });

  it("shows the search panel without a title bar", () => {
    const search = macos.find((w) => w.label === "search");

    expect(search?.url).toBe("search.html");
    expect(search?.decorations).toBe(false);
  });

  it("uses the same windows on every desktop system", () => {
    expect(windowsFor("windows")).toEqual(macos);
    expect(windowsFor("linux")).toEqual(macos);
  });
});

/** The commands a source file calls through `invoke("…")` or the main window's `call("…")`. */
function commandsIn(...files: string[]): string[] {
  const found = new Set<string>();
  for (const file of files) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    for (const match of source.matchAll(/\b(?:invoke|call)(?:<[^>]*>)?\("([a-z_]+)"/gu)) {
      if (match[1]) found.add(match[1]);
    }
  }
  return [...found].sort();
}

interface Capability {
  identifier: string;
  windows: string[];
  permissions: string[];
}

function capability(label: string): Capability {
  return JSON.parse(
    readFileSync(new URL(`../src-tauri/capabilities/${label}.json`, import.meta.url), "utf8"),
  ) as Capability;
}

const allowed = (label: string) =>
  capability(label)
    .permissions.filter((p) => p.startsWith("allow-"))
    .map((p) => p.slice("allow-".length).replaceAll("-", "_"))
    .sort();

describe("IPC allowlist", () => {
  // Each window may call exactly the commands its page calls; nothing else.
  const windows: Record<string, string[]> = {
    main: commandsIn("./main/api.ts"),
    search: commandsIn("./search/api.ts", "./search-main.tsx"),
    // The password window uses only the shared panel's `unlock`.
    unlock: [...commandsIn("./unlock-main.tsx"), "unlock"].sort(),
  };

  for (const [label, calls] of Object.entries(windows)) {
    it(`grants the ${label} window only the commands it calls`, () => {
      const granted = capability(label);
      expect(granted.windows).toEqual([label]);
      expect(calls.length).toBeGreaterThan(0);
      expect(allowed(label)).toEqual(calls);
    });
  }

  it("grants no core default set, only listening to events", () => {
    for (const label of Object.keys(windows)) {
      const core = capability(label).permissions.filter((p) => p.startsWith("core:"));
      expect(core.every((p) => p === "core:event:allow-listen" || p === "core:event:allow-unlisten")).toBe(true);
    }
  });

  it("lists every registered command in the build script's app manifest", () => {
    const build = readFileSync(new URL("../src-tauri/build.rs", import.meta.url), "utf8");
    const listed = [...build.matchAll(/^\s+"([a-z_]+)",$/gmu)].map((m) => m[1]).sort();
    const lib = readFileSync(new URL("../src-tauri/src/lib.rs", import.meta.url), "utf8");
    const handler = lib.slice(lib.indexOf("generate_handler!["), lib.indexOf("])", lib.indexOf("generate_handler![")));
    const registered = [...handler.matchAll(/::([a-z_]+),/gu)].map((m) => m[1]).sort();
    expect(listed).toEqual(registered);
    const called = new Set(Object.values(windows).flat());
    expect(registered.filter((c) => c !== undefined && !called.has(c))).toEqual([]);
  });
});
