import fs from "node:fs"; import path from "node:path";
const [dir, out, view, extra] = process.argv.slice(2);
let html = fs.readFileSync(path.join(dir, "index.html"), "utf8");
const assets = path.join(dir, "assets");
for (const f of fs.readdirSync(assets)) {
  const body = fs.readFileSync(path.join(assets, f), "utf8");
  if (f.endsWith(".css")) html = html.replace(new RegExp(`<link[^>]*${f}[^>]*>`), () => `<style>${body}</style>`);
}
const main = fs.readdirSync(assets).find(f => /^index-.*\.js$/.test(f));
html = html.replace(new RegExp(`<script[^>]*${main}[^>]*></script>`), "");
const js = fs.readFileSync(path.join(assets, main), "utf8");
const boot = (view ? `<script>window.__HEARTH_VIEW=${JSON.stringify(view)}</script>` : "") + (extra ? `<script>${extra}</script>` : "");
html = html.replace("</body>", () => `${boot}<style>#app{height:780px}</style><script type="module">${js.replace(/<\/script/g,"<\/script")}</script></body>`);
html = html.replace(/(data:image\/[^"'`\s)]+)|(\d+(?:\.\d+)?)(vh|dvh|svh)\b/g, (_, data, n) => (data ? data : `${Math.round(n * 7.8)}px`));
fs.writeFileSync(out, html);
