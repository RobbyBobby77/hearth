// A tiny fake Nexus Mods API for Hearth's e2e tests.
// Serves v1 REST, v2 GraphQL (collectionRevision), collection archive links and
// the files themselves. Usage: node mock-nexus.mjs <files dir> [port]
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import * as ai from "./mock-ai.mjs";
import { mockPort } from "./ports.mjs";

const [filesDir, portArg] = process.argv.slice(2);
const port = Number(portArg ?? mockPort);
const origin = `http://127.0.0.1:${port}`;
const DOMAIN = "skyrimspecialedition";
let premium = true;
let releasedAt = null;
let brokenUpdate = false;
let askAgain = false;
let holdUpdate = false;
let failDownload = false;
let collectionUpdate = false;
// The next `rateLimit` API requests (only those to `rateLimitPath`, when set)
// meet a spent allowance that comes back after `rateLimitSeconds`.
let rateLimit = 0;
let rateLimitPath = null;
let rateLimitSeconds = 4;
// The revision a request without one (the latest) gets.
let latestRevision = 1;
const requests = new Map();
const downloads = {};
let lastAuth = { authorization: null, apikey: null };

// modId -> { name, author, files: { fileId: archive file name } }
const MODS = {
  1234: { name: "Better Armor", author: "Armorer", version: "1.0", files: { 11: "Better Armor-1234-1-0-1700000000.zip" }, successor: [12, "Better Armor 1.1.zip", "1.1"] },
  2222: { name: "Lighting Overhaul", author: "Tester", version: "2.0", files: { 22: "Lighting FOMOD.zip" } },
  3333: { name: "Optional Snow", author: "Snowy", version: "1.1", files: { 33: "Optional Snow.zip" } },
};
const UPDATE_MODS = {
  4444: { name: "Woven Banners", author: "Weaver", version: "1.2", files: { 41: "Woven Banners.zip" }, successor: [42, "Woven Banners 1.3.zip", "1.3"] },
  5555: { name: "Winter Lanterns", author: "Lighter", version: "2.0", files: { 51: "Winter Lanterns.zip" }, successor: [52, "Winter Lanterns 2.1.zip", "2.1"] },
};
// Mods for a game Hearth doesn't know until Ask Hearth sets it up.
const OTHER_MODS = {
  6666: { name: "Better Lanterns", author: "Lighter", version: "1.2", files: { 66: "Better Lanterns 1.2.zip" } },
};
const ALL_MODS = { ...MODS, ...UPDATE_MODS, ...OTHER_MODS };
const hasSuccessor = (mod) => releasedAt !== null && mod?.successor && (mod !== MODS[1234] || collectionUpdate);
const fileFor = (mod, fileId) => {
  if (!hasSuccessor(mod) || Number(fileId) !== mod.successor[0]) return mod?.files[fileId];
  if (askAgain && mod === UPDATE_MODS[5555]) return "Winter Lanterns choices.zip";
  return mod.successor[1];
};
const md5 = (f) => crypto.createHash("md5").update(fs.readFileSync(path.join(filesDir, f))).digest("hex");
const size = (f) => fs.statSync(path.join(filesDir, f)).size;

// Nexus's answer once an account's allowance is spent: both limits at zero,
// and the reset in the "2026-11-22 01:00:00 +0000" form Nexus uses.
function spent(res) {
  const reset = new Date(Date.now() + rateLimitSeconds * 1000).toISOString()
    .replace("T", " ").replace(/\.\d+Z$/, " +0000");
  res.writeHead(429, {
    "content-type": "application/json", "x-rl-hourly-remaining": "0", "x-rl-daily-remaining": "0",
    "x-rl-hourly-reset": reset, "x-rl-daily-reset": reset,
  });
  res.end(JSON.stringify({ message: "Rate limit exceeded" }));
}

const json = (res, status, body) => {
  res.writeHead(status, { "content-type": "application/json", "x-rl-hourly-remaining": "99", "x-rl-daily-remaining": "999" });
  res.end(JSON.stringify(body));
};

function fileInfo(modId, fileId) {
  const m = ALL_MODS[modId];
  const f = fileFor(m, fileId);
  const isSuccessor = Number(fileId) === m.successor?.[0];
  const archived = releasedAt !== null && Number(fileId) === 41;
  return {
    file_id: Number(fileId), name: m.name, version: isSuccessor ? m.successor[2] : m.version,
    file_name: f, size_kb: Math.ceil(size(f) / 1024), size_in_bytes: size(f),
    is_primary: !archived, category_name: archived ? "ARCHIVED" : "MAIN",
    uploaded_timestamp: isSuccessor ? releasedAt : 1700000000,
  };
}

function revision(number = latestRevision) {
  const modFiles = Object.entries(MODS).flatMap(([modId, m]) =>
    Object.entries(m.files).map(([fileId, f]) => ({
      fileId: Number(fileId),
      optional: Number(modId) === 3333,
      file: { fileId: Number(fileId), modId: Number(modId), name: m.name, version: m.version, size: size(f), sizeInBytes: String(size(f)), uri: f, mod: { name: m.name, author: m.author, version: m.version }, game: { domainName: DOMAIN } },
    })),
  );
  return {
    id: number, revisionNumber: number, adultContent: false, fileSize: size("collection.zip"),
    downloadLink: "/v2/collections/testcol/revisions/1/download_link", status: "published", gameVersions: [],
    collection: { id: 1, slug: "testcol", name: "Test Collection", summary: "A small collection for testing.", tileImage: { url: null }, user: { name: "Tester", memberId: 1 }, game: { domainName: DOMAIN } },
    modFiles,
  };
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, origin);
  const p = url.pathname;
  let body = "";
  req.on("data", (c) => (body += c));
  req.on("end", () => {
    console.log(req.method, p + url.search);
    if (p === "/__browser-fixture") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(`<title>Mock Nexus</title><a href="nxm://${DOMAIN}/mods/3333/files/33?key=def&amp;expires=9999999999&amp;user_id=1">Slow download</a>`);
      return;
    }
    if (p === "/__set") {
      if (url.searchParams.has("premium")) premium = url.searchParams.get("premium") === "1";
      if (url.searchParams.has("updates")) releasedAt = url.searchParams.get("updates") === "1" ? Math.floor(Date.now() / 1000) : null;
      if (url.searchParams.has("collectionUpdate")) collectionUpdate = url.searchParams.get("collectionUpdate") === "1";
      if (url.searchParams.has("latestRevision")) latestRevision = Number(url.searchParams.get("latestRevision"));
      if (url.searchParams.has("broken")) brokenUpdate = url.searchParams.get("broken") === "1";
      if (url.searchParams.has("askAgain")) askAgain = url.searchParams.get("askAgain") === "1";
      if (url.searchParams.has("holdUpdate")) holdUpdate = url.searchParams.get("holdUpdate") === "1";
      if (url.searchParams.has("failDownload")) failDownload = url.searchParams.get("failDownload") === "1";
      if (url.searchParams.has("rateLimit")) {
        rateLimit = Number(url.searchParams.get("rateLimit"));
        rateLimitPath = url.searchParams.get("rateLimitPath");
        rateLimitSeconds = Number(url.searchParams.get("rateLimitSeconds") ?? 4);
      }
      return json(res, 200, { premium, releasedAt });
    }
    if (p === "/__requests") return json(res, 200, Object.fromEntries(requests));
    if (p === "/__downloads") return json(res, 200, downloads);
    if (p === "/__auth") return json(res, 200, lastAuth);
    if (p === "/__ai") return json(res, 200, ai.control(url));
    if (p.startsWith("/ai/")) return ai.answer(req, res, p.slice(4), body);
    requests.set(p, (requests.get(p) ?? 0) + 1);
    lastAuth = {
      authorization: req.headers.authorization ?? null,
      apikey: req.headers.apikey ?? null,
    };
    if (rateLimit > 0 && /^\/v\d\//.test(p) && (!rateLimitPath || p === rateLimitPath)) {
      rateLimit--;
      return spent(res);
    }
    if (p === "/oauth/authorize" && req.method === "GET") {
      const clientId = url.searchParams.get("client_id");
      const redirect = url.searchParams.get("redirect_uri") || "";
      const state = url.searchParams.get("state") || "";
      if (clientId !== "hearth-e2e-client" || url.searchParams.has("client_secret")) {
        return json(res, 400, { error: "unauthorized_client" });
      }
      let redirectUrl;
      try {
        redirectUrl = new URL(redirect);
      } catch {
        return json(res, 400, { error: "invalid_redirect" });
      }
      if (redirectUrl.hostname !== "127.0.0.1") return json(res, 400, { error: "invalid_redirect" });
      const join = redirect.includes("?") ? "&" : "?";
      res.writeHead(302, { location: `${redirect}${join}code=e2e-auth-code&state=${encodeURIComponent(state)}` });
      return res.end();
    }
    if ((p === "/oauth/token" || p === "/oauth/revoke") && req.method === "POST") {
      if (body.includes("client_secret")) return json(res, 400, { error: "invalid_client" });
      const params = new URLSearchParams(body);
      if (params.get("client_id") !== "hearth-e2e-client") return json(res, 400, { error: "unauthorized_client" });
      if (p === "/oauth/revoke") return json(res, 200, {});
      const grant = params.get("grant_type");
      if (grant !== "authorization_code" && grant !== "refresh_token") {
        return json(res, 400, { error: "unsupported_grant_type" });
      }
      return json(res, 200, {
        access_token: "e2e-access-token",
        refresh_token: "e2e-refresh-token",
        expires_in: 3600,
        token_type: "Bearer",
      });
    }
    if (p === "/v1/users/validate.json") {
      // Same shape as the live API, which repeats each flag with and without "?".
      return json(res, 200, { user_id: 1, key: "k", name: "Tester", "is_premium?": premium, "is_supporter?": false, email: "", profile_url: "", is_supporter: false, is_premium: premium });
    }
    if (p === "/v2/graphql") {
      const q = JSON.parse(body || "{}");
      if (String(q.query).includes("collectionRevision")) {
        return json(res, 200, { data: { collectionRevision: revision(q.variables?.revision ?? latestRevision) } });
      }
      return json(res, 200, { errors: [{ message: "unsupported query in mock" }] });
    }
    if (p === "/v2/collections/testcol/revisions/1/download_link") {
      return json(res, 200, { download_links: [{ name: "Mock", short_name: "mock", URI: `${origin}/files/collection.zip` }] });
    }
    let m;
    if (p === `/v1/games/${DOMAIN}/mods/updated.json`) {
      return json(res, 200, releasedAt === null ? [] : Object.keys(ALL_MODS).filter((id) => hasSuccessor(ALL_MODS[id])).map((id) => ({
        mod_id: Number(id), latest_file_update: releasedAt, latest_mod_activity: releasedAt,
      })));
    }
    if ((m = p.match(/^\/v1\/games\/[^/]+\/mods\/(\d+)\/files\/(\d+)\/download_link\.json$/))) {
      const [, modId, fileId] = m;
      if (!premium && !url.searchParams.get("key")) return json(res, 403, { message: "You don't have permission to get download links from the API without visting nexusmods.com - this is for premium users only." });
      const f = fileFor(ALL_MODS[modId], fileId);
      if (!f) return json(res, 404, { message: "File not found" });
      return json(res, 200, [{ name: "Mock CDN", short_name: "mock", URI: `${origin}/files/${encodeURIComponent(f)}` }]);
    }
    if ((m = p.match(/^\/v1\/games\/[^/]+\/mods\/md5_search\/([0-9a-f]+)\.json$/))) {
      for (const [modId, mod] of Object.entries(MODS))
        for (const [fileId, f] of Object.entries(mod.files))
          if (md5(f) === m[1]) return json(res, 200, [{ mod: { mod_id: Number(modId), name: mod.name, version: mod.version, author: mod.author, domain_name: DOMAIN, contains_adult_content: false }, file_details: fileInfo(modId, fileId) }]);
      return json(res, 404, { message: "No file found" });
    }
    if ((m = p.match(/^\/v1\/games\/[^/]+\/mods\/(\d+)\/files\.json$/))) {
      const mod = ALL_MODS[m[1]];
      if (!mod) return json(res, 404, { message: "Mod not found" });
      const ids = Object.keys(mod.files);
      if (hasSuccessor(mod)) ids.push(mod.successor[0]);
      const file_updates = releasedAt !== null && m[1] === "4444"
        ? [{ old_file_id: 41, new_file_id: 42, uploaded_timestamp: releasedAt }]
        : [];
      return json(res, 200, { files: ids.map((fid) => fileInfo(m[1], fid)), file_updates });
    }
    if ((m = p.match(/^\/v1\/games\/([^/]+)\.json$/))) {
      return json(res, 200, {
        id: 1704, name: m[1] === "examplequest" ? "Example Quest" : "Skyrim Special Edition", domain_name: m[1],
        categories: [
          { category_id: 8, name: "Armour", parent_category: false },
          { category_id: 13, name: "Gameplay", parent_category: false },
          { category_id: 39, name: "Visuals", parent_category: false },
          { category_id: 54, name: "Weapons", parent_category: false },
        ],
      });
    }
    if ((m = p.match(/^\/v1\/games\/[^/]+\/mods\/(\d+)\.json$/))) {
      const mod = ALL_MODS[m[1]];
      if (!mod) return json(res, 404, { message: "Mod not found" });
      const categoryFor = { 1234: 8, 2222: 39, 3333: 13, 4444: 54, 5555: 54 };
      return json(res, 200, {
        mod_id: Number(m[1]), name: mod.name, version: mod.version, author: mod.author,
        domain_name: DOMAIN, contains_adult_content: false, available: true,
        category_id: categoryFor[m[1]] ?? 13,
      });
    }
    if (p.startsWith("/files/")) {
      const name = decodeURIComponent(p.slice(7));
      if (name === "Woven Banners 1.3.zip") {
        if (holdUpdate) return; // The fixture cancels while waiting for headers.
        if (failDownload) return json(res, 404, { message: "File no longer available" });
      }
      if (brokenUpdate && name === "Woven Banners 1.3.zip") {
        res.writeHead(200, { "content-type": "application/zip" });
        return res.end("invalid archive");
      }
      const f = path.join(filesDir, name);
      if (!fs.existsSync(f)) return json(res, 404, { message: "no file" });
      downloads[name] = (downloads[name] ?? 0) + 1;
      res.writeHead(200, { "content-type": "application/octet-stream", "content-length": fs.statSync(f).size, "content-disposition": `attachment; filename="${path.basename(f)}"` });
      return fs.createReadStream(f).pipe(res);
    }
    json(res, 404, { message: `mock: no route for ${p}` });
  });
});
server.listen(port, "127.0.0.1", () => console.log(`mock nexus on ${origin}`));
