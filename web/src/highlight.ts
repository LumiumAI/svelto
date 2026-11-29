import lua from "@shikijs/langs/lua";
import rust from "@shikijs/langs/rust";
import githubDark from "@shikijs/themes/github-dark";
import {
  createHighlighterCore,
  type HighlighterCore,
  type ThemedToken,
} from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";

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
    engine: createJavaScriptRegexEngine(),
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
  appendTokens(container, tokens);
  return container;
}

export async function highlightSource(source: string): Promise<HTMLSpanElement> {
  const highlighter = await loadHighlighter();
  const container = document.createElement("span");
  container.className = "shiki";
  let cursor = 0;
  for (const script of sourceScripts(source)) {
    container.append(source.slice(cursor, script.start));
    const { tokens } = highlighter.codeToTokens(source.slice(script.start, script.end), {
      lang: script.language,
      theme: THEME,
    });
    appendTokens(container, tokens);
    cursor = script.end;
  }
  container.append(source.slice(cursor));
  return container;
}

interface SourceScript {
  start: number;
  end: number;
  language: HighlightLanguage;
}

const SCRIPT_PATTERN = /<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi;

function sourceScripts(source: string): SourceScript[] {
  const scripts: SourceScript[] = [];
  for (const match of source.matchAll(SCRIPT_PATTERN)) {
    const language = scriptLanguage(match[1]);
    if (!language) continue;
    const start = (match.index ?? 0) + match[0].indexOf(">") + 1;
    scripts.push({ start, end: start + match[2].length, language });
  }
  return scripts;
}

function scriptLanguage(attributes: string): HighlightLanguage | undefined {
  const match = /(?:^|\s)lang\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/i.exec(attributes);
  const language = (match?.[1] ?? match?.[2] ?? match?.[3] ?? "").toLowerCase();
  if (language === "lua") return "lua";
  if (language === "rs" || language === "rust") return "rust";
  return undefined;
}

function appendTokens(container: HTMLSpanElement, tokens: ThemedToken[][]): void {
  for (const [lineIndex, line] of tokens.entries()) {
    if (lineIndex > 0) container.append("\n");
    for (const token of line) {
      const span = document.createElement("span");
      span.textContent = token.content;
      applyTokenStyle(span, token);
      container.append(span);
    }
  }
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
