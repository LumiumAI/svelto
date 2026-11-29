import lua from "@shikijs/langs/lua";
import rust from "@shikijs/langs/rust";
import githubDark from "@shikijs/themes/github-dark";
import {
  createHighlighterCore,
  type HighlighterCore,
  type ThemedToken,
} from "shiki/core";
import { createOnigurumaEngine } from "shiki/engine/oniguruma";
import onigWasmUrl from "shiki/onig.wasm?url";

export type HighlightLanguage = "lua" | "rust";

const THEME = "github-dark";
const ITALIC = 1;
const BOLD = 2;
const UNDERLINE = 4;
const STRIKETHROUGH = 8;

let highlighterPromise: Promise<HighlighterCore> | undefined;

function loadHighlighter(): Promise<HighlighterCore> {
  highlighterPromise ??= createHighlighterCore({
    themes: [githubDark],
    langs: [lua, rust],
    engine: createOnigurumaEngine(() => fetch(onigWasmUrl)),
  }).catch((error: unknown) => {
    highlighterPromise = undefined;
    throw error;
  });
  return highlighterPromise;
}

export async function highlightCode(
  code: string,
  language: HighlightLanguage,
): Promise<HTMLSpanElement> {
  const highlighter = await loadHighlighter();
  const { tokens } = highlighter.codeToTokens(code, { lang: language, theme: THEME });
  const container = document.createElement("span");
  container.className = "shiki";
  for (const [lineIndex, line] of tokens.entries()) {
    if (lineIndex > 0) container.append("\n");
    for (const token of line) {
      const span = document.createElement("span");
      span.textContent = token.content;
      applyTokenStyle(span, token);
      container.append(span);
    }
  }
  return container;
}

function applyTokenStyle(element: HTMLSpanElement, token: ThemedToken): void {
  if (token.color) element.style.color = token.color;
  const fontStyle = token.fontStyle;
  if (!fontStyle || fontStyle < 0) return;
  if (fontStyle & ITALIC) element.style.fontStyle = "italic";
  if (fontStyle & BOLD) element.style.fontWeight = "bold";
  if (fontStyle & UNDERLINE) element.style.textDecoration = "underline";
  if (fontStyle & STRIKETHROUGH) element.style.textDecoration = "line-through";
}
