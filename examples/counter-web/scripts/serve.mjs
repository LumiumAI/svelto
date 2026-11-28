#!/usr/bin/env node
// Minimal dependency-free static server for the counter-web example.
//
// Usage: node scripts/serve.mjs [port]
//        PORT=3000 node scripts/serve.mjs

import { createReadStream } from "node:fs";
import { realpath, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const port = Number(process.env.PORT ?? process.argv[2] ?? 8080);

const contentTypes = {
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".svg": "image/svg+xml",
  ".ts": "text/typescript; charset=utf-8",
  ".wasm": "application/wasm",
};

async function resolveFile(pathname) {
  const candidate = normalize(join(root, pathname));
  if (candidate !== root && !candidate.startsWith(root + sep)) {
    return null;
  }

  const info = await stat(candidate).catch(() => null);
  if (!info) {
    return null;
  }
  if (info.isDirectory()) {
    return resolveFile(join(pathname, "index.html"));
  }
  const [realRoot, realCandidate] = await Promise.all([
    realpath(root),
    realpath(candidate).catch(() => null),
  ]);
  if (
    !realCandidate ||
    (realCandidate !== realRoot && !realCandidate.startsWith(realRoot + sep))
  ) {
    return null;
  }
  return info.isFile() ? realCandidate : null;
}

const server = createServer(async (request, response) => {
  try {
    const url = new URL(request.url ?? "/", "http://localhost");
    const pathname = decodeURIComponent(url.pathname);
    const file = await resolveFile(pathname === "/" ? "/index.html" : pathname);

    if (!file) {
      response.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
      response.end(`404 Not found: ${pathname}\n`);
      return;
    }

    response.writeHead(200, {
      "cache-control": "no-store",
      "content-type": contentTypes[extname(file)] ?? "application/octet-stream",
    });
    createReadStream(file)
      .on("error", (error) => {
        console.error(error);
        response.destroy(error);
      })
      .pipe(response);
  } catch (error) {
    response.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
    response.end(`${error}\n`);
  }
});

server.listen(port, "127.0.0.1", () => {
  console.log(`counter-web: http://127.0.0.1:${port}`);
});
