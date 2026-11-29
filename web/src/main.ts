import { compileLua, compileRust } from "./compiler";
import { mountCounter } from "./counter-live";
import { SveltoLuaRuntime } from "./runtime";
import { DEFAULT_LUA_SOURCE, DEFAULT_RUST_SOURCE } from "./samples";
import "./style.css";

type Language = "lua" | "rust";

const app = requiredElement<HTMLDivElement>("app");
app.innerHTML = `
  <header class="page-header">
    <div>
      <p class="eyebrow">Native compiler · real browser DOM</p>
      <h1>Svelto Playground</h1>
    </div>
    <p class="intro">Compile a component, inspect generated code, and exercise the Lua reactive runtime.</p>
  </header>

  <main class="workspace">
    <div class="pane pane-left">
      <section class="panel editor-panel" aria-labelledby="source-title">
        <div class="panel-heading">
          <div>
            <p class="eyebrow">Input</p>
            <h2 id="source-title">Component source</h2>
          </div>
          <label class="language-label" for="language">Script language
            <select id="language">
              <option value="lua">Lua</option>
              <option value="rust">Rust</option>
            </select>
          </label>
        </div>
        <div class="editor-toolbar">
          <span>.svelte</span>
          <button id="run" type="button">Run <kbd>Ctrl ↵</kbd></button>
        </div>
        <div class="editor">
          <pre id="source-highlight" class="editor-highlight" aria-hidden="true"></pre>
          <textarea id="source" aria-label="Svelte component source" spellcheck="false" wrap="off"></textarea>
        </div>
        <p id="mode-note" class="mode-note"></p>
      </section>

      <section id="error-panel" class="panel error-panel" aria-labelledby="error-title" hidden>
        <div class="panel-heading">
          <div>
            <p class="eyebrow">Diagnostic</p>
            <h2 id="error-title">Errors</h2>
          </div>
        </div>
        <pre id="errors" role="alert"></pre>
      </section>
    </div>

    <div class="pane pane-right">
      <section class="panel result-panel">
        <div class="panel-heading result-heading">
          <div class="tab-list" role="tablist" aria-label="Result view">
            <button class="tab is-active" type="button" role="tab" data-tab="output" aria-selected="true" aria-controls="output-view">Output</button>
            <button class="tab" type="button" role="tab" data-tab="code" aria-selected="false" aria-controls="code-view">Compiled code</button>
          </div>
          <div class="result-meta">
            <span id="origin" class="badge">Not compiled</span>
            <span id="status" class="status" role="status">Ready</span>
          </div>
        </div>
        <div id="output-view" class="tab-view output-view" role="tabpanel">
          <div id="preview" class="preview" aria-label="Rendered component"></div>
        </div>
        <div id="code-view" class="tab-view code-view" role="tabpanel" hidden>
          <pre id="generated" tabindex="0">Run a component to see its generated code.</pre>
          <p id="warnings" class="warnings" hidden></p>
        </div>
      </section>
    </div>
  </main>
`;

const language = requiredElement<HTMLSelectElement>("language");
const source = requiredElement<HTMLTextAreaElement>("source");
const sourceHighlight = requiredElement<HTMLPreElement>("source-highlight");
const run = requiredElement<HTMLButtonElement>("run");
const generated = requiredElement<HTMLPreElement>("generated");
const origin = requiredElement<HTMLSpanElement>("origin");
const warnings = requiredElement<HTMLParagraphElement>("warnings");
const preview = requiredElement<HTMLDivElement>("preview");
const status = requiredElement<HTMLSpanElement>("status");
const modeNote = requiredElement<HTMLParagraphElement>("mode-note");
const errorPanel = requiredElement<HTMLElement>("error-panel");
const errors = requiredElement<HTMLPreElement>("errors");
const resultTabs = [...document.querySelectorAll<HTMLButtonElement>("[data-tab]")];
const resultViews: Record<string, HTMLElement> = {
  output: requiredElement<HTMLElement>("output-view"),
  code: requiredElement<HTMLElement>("code-view"),
};

for (const tab of resultTabs) {
  tab.addEventListener("click", () => selectResultTab(tab.dataset.tab ?? "output"));
}

function selectResultTab(name: string): void {
  for (const tab of resultTabs) {
    const active = tab.dataset.tab === name;
    tab.classList.toggle("is-active", active);
    tab.setAttribute("aria-selected", String(active));
  }
  for (const [key, view] of Object.entries(resultViews)) {
    view.hidden = key !== name;
  }
}

const sources: Record<Language, string> = {
  lua: DEFAULT_LUA_SOURCE,
  rust: DEFAULT_RUST_SOURCE,
};
let activeRuntime: SveltoLuaRuntime | undefined;
let activeRustDispose: (() => void) | undefined;
let selectedLanguage: Language = "lua";
let runSequence = 0;
let editorHighlightSequence = 0;
let running = false;

source.value = sources.lua;
updateModeNote();
updateEditorHighlight();

language.addEventListener("change", () => {
  const next = language.value as Language;
  sources[selectedLanguage] = source.value;
  selectedLanguage = next;
  source.value = sources[next];
  runSequence += 1;
  updateModeNote();
  updateEditorHighlight();
});
run.addEventListener("click", () => void runComponent());
source.addEventListener("input", updateEditorHighlight);
source.addEventListener("scroll", syncEditorScroll, { passive: true });
source.addEventListener("keydown", (event) => {
  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    void runComponent();
  }
});

if (document.readyState === "complete") {
  void runComponent();
} else {
  window.addEventListener("load", () => void runComponent(), { once: true });
}

function currentLanguage(): Language {
  return selectedLanguage;
}

function updateEditorHighlight(): void {
  const code = source.value;
  const sequence = ++editorHighlightSequence;
  sourceHighlight.textContent = code;
  source.classList.add("is-highlighted");
  syncEditorScroll();
  void (async () => {
    try {
      const { highlightSource } = await import("./highlight");
      const highlighted = await highlightSource(code);
      if (sequence !== editorHighlightSequence) return;
      sourceHighlight.replaceChildren(highlighted);
      syncEditorScroll();
    } catch (error) {
      console.warn("Source syntax highlighting unavailable", error);
    }
  })();
}

function syncEditorScroll(): void {
  sourceHighlight.scrollTop = source.scrollTop;
  sourceHighlight.scrollLeft = source.scrollLeft;
}

function updateModeNote(): void {
  modeNote.textContent =
    currentLanguage() === "rust"
      ? "The canonical Counter runs from precompiled Rust WASM through svelte-backend-web. Edited Rust sources are inspection-only because rustc does not run in this browser."
      : "Lua mode runs generated Lua with Fengari against the real DOM (Fengari embeds Lua 5.3).";
}

async function runComponent(): Promise<void> {
  if (running) return;
  running = true;
  const sequence = ++runSequence;
  const selected = currentLanguage();
  const componentSource = source.value;
  run.disabled = true;
  status.textContent = "Compiling…";
  clearErrors();

  try {
    if (activeRuntime) {
      const previous = activeRuntime;
      activeRuntime = undefined;
      previous.dispose();
    }
    if (activeRustDispose) {
      const dispose = activeRustDispose;
      activeRustDispose = undefined;
      dispose();
    }
    preview.replaceChildren();

    const result =
      selected === "lua"
        ? await compileLua(componentSource)
        : await compileRust(componentSource);
    if (sequence !== runSequence) return;

    generated.textContent = result.code;
    delete generated.dataset.highlighted;
    void highlightGenerated(result.code, selected);
    origin.textContent = result.origin === "sample" ? "Development sample" : "WASM compiler";
    origin.dataset.origin = result.origin;
    warnings.hidden = result.warnings.length === 0;
    warnings.textContent = result.warnings.join("\n");

    if (selected === "rust") {
      if (componentSource === DEFAULT_RUST_SOURCE) {
        const dispose = await mountCounter(preview, 0);
        if (sequence !== runSequence) {
          dispose();
          return;
        }
        activeRustDispose = dispose;
        status.textContent = "Rust Counter mounted";
      } else {
        const notice = document.createElement("p");
        notice.className = "rust-notice";
        notice.textContent =
          "Edited Rust is inspection-only. The canonical Counter runs from precompiled Rust WASM; rustc does not run in this browser.";
        preview.append(notice);
        status.textContent = "Rust + IR generated";
      }
      return;
    }

    const runtime = new SveltoLuaRuntime(preview, {
      chunkName: "Playground.lua",
      onError: (message) => {
        if (sequence === runSequence) showError(message);
      },
    });
    activeRuntime = runtime;
    runtime.executeModule(result.code);
    status.textContent = result.origin === "sample" ? "Sample mounted" : "Component mounted";
  } catch (error) {
    if (sequence !== runSequence) return;
    let teardownFailure: unknown;
    try {
      activeRuntime?.dispose();
    } catch (disposeError) {
      teardownFailure = disposeError;
    }
    try {
      activeRustDispose?.();
    } catch (disposeError) {
      teardownFailure ??= disposeError;
    }
    activeRuntime = undefined;
    activeRustDispose = undefined;
    const message = error instanceof Error ? error.message : String(error);
    showError(
      teardownFailure === undefined
        ? message
        : `${message}\nTeardown error: ${String(teardownFailure)}`,
    );
    status.textContent = "Failed";
  } finally {
    running = false;
    run.disabled = false;
    if (sequence !== runSequence) status.textContent = "Ready";
  }
}

async function highlightGenerated(code: string, language: Language): Promise<void> {
  try {
    const { highlightCode } = await import("./highlight");
    const highlighted = await highlightCode(code, language);
    if (generated.textContent !== code) return;
    const { scrollTop, scrollLeft } = generated;
    generated.replaceChildren(highlighted);
    generated.scrollTop = scrollTop;
    generated.scrollLeft = scrollLeft;
    generated.dataset.highlighted = language;
  } catch (error) {
    console.warn("Generated code syntax highlighting unavailable", error);
  }
}

function showError(message: string): void {
  errors.textContent = message;
  errorPanel.hidden = false;
}

function clearErrors(): void {
  errors.textContent = "";
  errorPanel.hidden = true;
}

function requiredElement<T extends HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`Missing playground element #${id}`);
  return element as T;
}
