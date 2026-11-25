// Read Vortex source as syntax only. Its modules are never loaded.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "../../app/node_modules/typescript/lib/typescript.js";
import { staticRules } from "./rules.mjs";

const stores = {
  steam: /^(steam(?:app)?ids?|steam)$/i,
  gog: /^(gog(?:app)?ids?|gog)$/i,
  epic: /^(epic(?:app)?(?:ids?|name)|epic)$/i,
  xbox: /^(xbox(?:app)?ids?|xbox|msid|msstoreids?)$/i,
};

function storeName(name) {
  return Object.keys(stores).find((store) => stores[store].test(name.replaceAll("_", "")));
}

function* walk(node) {
  yield node;
  for (const child of node.getChildren()) yield* walk(child);
}

function sourceFiles(dir, recursive = true) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      return recursive && !/^(\.|node_modules$|dist$|build$|tests?$|fixtures$)/i.test(entry.name)
        ? sourceFiles(file) : [];
    }
    if (!/\.[jt]sx?$/.test(file) || /\.(test|spec|d)\.[jt]sx?$/.test(file)) return [];
    return [ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true)];
  });
}

function propertyName(node) {
  return node && (ts.isIdentifier(node) || ts.isStringLiteral(node)) ? node.text : undefined;
}

function properties(object) {
  return new Map(object.properties.flatMap((prop) => {
    const name = propertyName(prop.name);
    if (name === undefined) return [];
    return [[name, ts.isPropertyAssignment(prop) ? prop.initializer
      : ts.isShorthandPropertyAssignment(prop) ? prop.name : prop]];
  }));
}

function resolveIdentifier(node, indexes) {
  const index = indexes.get(path.normalize(node.getSourceFile().fileName));
  const definitions = index.declarations.get(node.text);
  if (definitions?.length === 1) return definitions[0];
  const imported = index.imports.get(node.text);
  if (!imported) return undefined;
  const candidates = indexes.get(imported.file)?.declarations.get(imported.name);
  if (candidates?.length === 1) return candidates[0];
}

function platformCondition(node) {
  if (!ts.isBinaryExpression(node) || node.left.getText() !== "process.platform"
      || !ts.isStringLiteral(node.right)) return undefined;
  if (node.operatorToken.kind === ts.SyntaxKind.EqualsEqualsEqualsToken) {
    return node.right.text === "win32";
  }
  if (node.operatorToken.kind === ts.SyntaxKind.ExclamationEqualsEqualsToken) {
    return node.right.text !== "win32";
  }
}

function windowsCondition(node, indexes) {
  if (ts.isIdentifier(node)) node = resolveIdentifier(node, indexes) ?? node;
  return platformCondition(node);
}

function constant(node, indexes, seen = new Set()) {
  if (!node || seen.has(node)) return undefined;
  const read = (child) => constant(child, indexes, new Set([...seen, node]));
  if (ts.isStringLiteralLike(node)) return node.text;
  if (ts.isNumericLiteral(node)) return Number(node.text);
  if (ts.isTemplateExpression(node)) {
    let value = node.head.text;
    for (const span of node.templateSpans) {
      const part = read(span.expression);
      if (typeof part !== "string" && typeof part !== "number") return undefined;
      value += part + span.literal.text;
    }
    return value;
  }
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)
      || ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.PlusToken) {
    return read(node.expression ?? node.operand);
  }
  if (ts.isIdentifier(node)) return read(resolveIdentifier(node, indexes));
  if (ts.isArrayLiteralExpression(node)) {
    const values = node.elements.map(read);
    if (values.every((value) => value !== undefined)) return values;
  }
  if (ts.isConditionalExpression(node)) {
    const condition = windowsCondition(node.condition, indexes);
    if (condition !== undefined) return read(condition ? node.whenTrue : node.whenFalse);
  }
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
    const left = read(node.left);
    const right = read(node.right);
    if (typeof left === "string" && typeof right === "string") return left + right;
  }
  if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && !node.arguments.length) {
    const fn = resolveIdentifier(node.expression, indexes);
    if (fn && (ts.isFunctionDeclaration(fn) || ts.isFunctionExpression(fn)
        || ts.isArrowFunction(fn)) && !fn.parameters.length) return read(fn);
  }
  if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)
      && ["VortexGameId", "NexusGameDomain"].includes(node.expression.text)
      && node.arguments.length === 1) return read(node.arguments[0]);
  if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)) {
    if (node.expression.getText() === "path.join") {
      const parts = node.arguments.map(read);
      if (parts.every((part) => typeof part === "string")) return parts.join("/");
    }
    if (node.expression.name.text === "toString" && !node.arguments.length) {
      const value = read(node.expression.expression);
      if (typeof value === "number") return String(value);
    }
  }
  if (ts.isArrowFunction(node) || ts.isFunctionExpression(node) || ts.isFunctionDeclaration(node)
      || ts.isMethodDeclaration(node)) {
    if (!node.body) return undefined;
    if (!ts.isBlock(node.body)) return read(node.body);
    const first = node.body.statements[0];
    if (first && ts.isReturnStatement(first)) return read(first.expression);
    if (first && ts.isIfStatement(first) && platformCondition(first.expression) === true) {
      const statement = ts.isBlock(first.thenStatement)
        ? first.thenStatement.statements[0] : first.thenStatement;
      if (statement && ts.isReturnStatement(statement)) return read(statement.expression);
    }
  }
}

function indexSources(sources) {
  const indexes = new Map(sources.map((source) => [path.normalize(source.fileName), {
    declarations: new Map(), imports: new Map(),
  }]));
  for (const source of sources) {
    const { declarations, imports } = indexes.get(path.normalize(source.fileName));
    for (const node of walk(source)) {
      const name = propertyName(node.name);
      if (name && (ts.isVariableDeclaration(node) && node.initializer
          || ts.isFunctionDeclaration(node) || ts.isClassDeclaration(node))) {
        const definitions = declarations.get(name) ?? [];
        definitions.push(node.initializer ?? node);
        declarations.set(name, definitions);
        if (node.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.DefaultKeyword)) {
          declarations.set("default", definitions);
        }
      }
      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)
          && node.moduleSpecifier.text.startsWith(".") && node.importClause) {
        const base = path.resolve(path.dirname(source.fileName), node.moduleSpecifier.text);
        const stem = base.replace(/\.[jt]sx?$/, "");
        const file = [base, ...[".js", ".ts", ".tsx"].map((ext) => stem + ext)]
          .find((candidate) => indexes.has(candidate));
        if (node.importClause.name) {
          imports.set(node.importClause.name.text, { file, name: "default" });
        }
        const { namedBindings } = node.importClause;
        if (namedBindings && ts.isNamedImports(namedBindings)) {
          for (const specifier of namedBindings.elements) {
            imports.set(specifier.name.text, { file, name: (specifier.propertyName ?? specifier.name).text });
          }
        }
      }
    }
  }
  return indexes;
}

function registrationFields(argument, indexes) {
  if (argument && ts.isIdentifier(argument)) argument = resolveIdentifier(argument, indexes);
  if (argument && ts.isObjectLiteralExpression(argument)) {
    return { fields: properties(argument), dynamic: argument.properties.some(ts.isSpreadAssignment) };
  }
  if (argument && ts.isNewExpression(argument) && ts.isIdentifier(argument.expression)) {
    const cls = resolveIdentifier(argument.expression, indexes);
    if (cls && ts.isClassDeclaration(cls)) {
      const fields = new Map();
      for (const member of cls.members) {
        const name = propertyName(member.name);
        if (name) fields.set(name, member.initializer ?? member);
        if (!ts.isConstructorDeclaration(member) || !member.body) continue;
        for (const stmt of member.body.statements) {
          if (!ts.isExpressionStatement(stmt) || !ts.isBinaryExpression(stmt.expression)) continue;
          const { left, right, operatorToken } = stmt.expression;
          if (operatorToken.kind === ts.SyntaxKind.EqualsToken && ts.isPropertyAccessExpression(left)
              && left.expression.kind === ts.SyntaxKind.ThisKeyword) fields.set(left.name.text, right);
        }
      }
      return { fields, dynamic: true };
    }
  }
  return { fields: new Map(), dynamic: true };
}

export function relativePath(value) {
  if (typeof value !== "string" || !value.length || /[<>:"|?*\x00-\x1f]/.test(value)) return null;
  const normalized = value.replaceAll("\\", "/");
  if (normalized === ".") return normalized;
  return normalized.split("/").every((part) => part && !/[. ]$/.test(part)
    && !/^(?:con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[1-9¹²³])\s*(?:\.|$)/i.test(part))
    ? normalized : null;
}

function storeIds(fields, indexes) {
  const result = { steam: [], gog: [], epic: [], xbox: [] };
  function add(store, value) {
    if (!store || (typeof value !== "string" && typeof value !== "number")) return;
    const id = String(value);
    if (!id.trim() || result[store].includes(id)) return;
    if ((store === "steam" || store === "gog") && !/^\d+$/.test(id)) return;
    if (store === "steam" && !(Number(id) > 0 && Number(id) <= 0xffffffff)) return;
    result[store].push(id);
  }
  for (const key of ["details", "environment"]) {
    const node = fields.get(key);
    if (!node || !ts.isObjectLiteralExpression(node)) continue;
    for (const [name, expression] of properties(node)) {
      const value = constant(expression, indexes);
      for (const id of [value].flat()) add(storeName(name), id);
    }
  }
  const query = fields.get("queryPath");
  const discovery = query && ts.isIdentifier(query) ? resolveIdentifier(query, indexes) : query;
  if (!discovery) return result;
  for (const node of walk(discovery)) {
    if (!ts.isCallExpression(node) || !ts.isPropertyAccessExpression(node.expression)) continue;
    const [ids, store] = node.arguments;
    if (node.expression.name.text === "findByAppId" && ids) {
      const explicit = constant(store, indexes);
      for (const item of ts.isArrayLiteralExpression(ids) ? ids.elements : [ids]) {
        add(storeName(typeof explicit === "string" ? explicit : item.getText()), constant(item, indexes));
      }
    }
    if (node.expression.name.text === "RegGetValue") {
      const key = constant(store, indexes);
      const match = typeof key === "string" && key.match(/\\GOG\.com\\Games\\(\d+)$/i);
      if (match) add("gog", match[1]);
    }
  }
  return result;
}

const features = new Map([
  ["registerInstaller", "custom installer"],
  ["registerInstallers", "custom installer"],
  ["registerModType", "mod types"],
  ["registerModTypes", "mod types"],
  ["registerLoadOrder", "load order"],
  ["registerLoadOrderPage", "load order"],
  ["registerLoadOrderEntry", "load order"],
  ["registerDeploymentMethod", "custom deployment"],
  ["registerMerge", "custom deployment"],
  ["registerModActivator", "custom deployment"],
  ["requireExtension", "extension dependency"],
  ["bepinexAddGame", "extension dependency"],
  ["ummAddGame", "extension dependency"],
  ["RegGetValue", "registry lookup"],
]);

export function scanExtension(dir, extension, { community = false } = {}) {
  const root = path.join(dir, extension);
  let author;
  for (const metadata of ["info.json", "package.json"]) {
    try {
      const entry = JSON.parse(readFileSync(path.join(root, metadata), "utf8")).author;
      const name = typeof entry === "string" ? entry : entry?.name;
      author = name?.split(/[<(\r\n]/, 1)[0].trim();
      if (author?.includes("@")) author = undefined;
      if (author) break;
    } catch { /* Optional attribution metadata. */ }
  }
  const sources = sourceFiles(path.join(root, "src"));
  if (community) sources.push(...sourceFiles(root, !existsSync(path.join(root, "src"))));
  const indexes = indexSources(sources);
  const read = (node) => constant(node, indexes);
  const compiler = staticRules({ read, resolve: (node) => resolveIdentifier(node, indexes), properties, relativePath });
  const reasons = new Set();
  const notes = new Set();
  const registrations = [];
  const installers = [];
  const modTypes = [];
  const frameworkCalls = [];
  const setups = [];
  for (const source of sources) {
    if (source.parseDiagnostics.length) reasons.add("source needs parser review");
    for (const node of walk(source)) {
      if (!ts.isCallExpression(node)) continue;
      const name = ts.isPropertyAccessExpression(node.expression)
        ? node.expression.name.text : propertyName(node.expression);
      if (name === "registerInstaller") installers.push(node);
      else if (name === "registerModType") modTypes.push(node);
      else if (name === "bepinexAddGame"
        || name === "requireExtension" && read(node.arguments[0]) === "modtype-bepinex") frameworkCalls.push(name);
      else if (features.has(name)) reasons.add(features.get(name));
      if (name === "registerMainPage" && constant(node.arguments[1], indexes) === "Load Order") {
        reasons.add("load order");
      }
      if (["on", "onAsync"].includes(name) && /deploy|purge/i.test(read(node.arguments[0]) ?? "")) {
        reasons.add("custom deployment");
      }
      if (name !== "registerGame" && name !== "registerGameStub") continue;
      const stub = name === "registerGameStub";
      const { fields, dynamic } = registrationFields(node.arguments[0], indexes);
      if (stub) reasons.add("external extension stub");
      if (dynamic) reasons.add("registration needs manual review");
      const field = (name) => read(fields.get(name));
      const id = field("id") ?? null;
      const displayName = field("name") ?? null;
      const details = fields.get("details");
      const detailFields = details && ts.isObjectLiteralExpression(details) ? properties(details) : new Map();
      const domainField = fields.get("nexusDomain") ?? detailFields.get("nexusPageId");
      const nexusDomain = (domainField ? constant(domainField, indexes) : id) ?? null;
      const modFolder = relativePath(field("queryModPath"));
      const executable = relativePath(field("executable"));
      const detectionFiles = field("requiredFiles");
      const requiredFiles = Array.isArray(detectionFiles) && detectionFiles.every(relativePath)
        ? detectionFiles.map(relativePath) : null;
      if (!modFolder) reasons.add("dynamic or external mod path");
      if (!executable?.toLowerCase().endsWith(".exe")) reasons.add("unresolved Windows executable");
      if (!requiredFiles) reasons.add("unresolved detection files");
      if (![id, nexusDomain].every((value) => typeof value === "string" && /^[a-z0-9_-]+$/.test(value))
          || typeof displayName !== "string" || !displayName.trim()) reasons.add("unresolved game metadata");
      if (fields.has("setup")) setups.push(fields.get("setup"));
      if (fields.has("requiresLauncher")) reasons.add("custom launcher");
      const tools = fields.get("supportedTools") ?? fields.get("supportedToos");
      if (tools && !(ts.isArrayLiteralExpression(tools) && tools.elements.length === 0)) {
        const resolved = ts.isIdentifier(tools) ? resolveIdentifier(tools, indexes) : tools;
        if (!resolved || !ts.isArrayLiteralExpression(resolved) || resolved.elements.length) {
          notes.add("Vortex-only tools omitted");
        }
      }
      if (fields.has("mergeMods") && fields.get("mergeMods").kind !== ts.SyntaxKind.TrueKeyword
          || ["modTypes", "deployment", "onDeploy", "onPurge"].some((key) => fields.has(key))) {
        reasons.add("custom deployment");
      }
      const installRules = [];
      const stores = storeIds(fields, indexes);
      if (stores.steam.length > 1
          && detectionFiles?.some?.((file) => /^(?:oblivion|tesv)\.exe$/i.test(file))
          && !["oblivion", "skyrim"].includes(id)) reasons.add("shared base-game install");
      const namedTargets = [];
      if (fields.has("getModPaths")) {
        const paths = compiler.modPaths(fields.get("getModPaths"));
        if (paths) {
          const defaultTarget = paths.find(({ name }) => !name);
          if (defaultTarget && defaultTarget.location[1] !== modFolder) reasons.add("conflicting default mod path");
          namedTargets.push(...paths.filter(({ name }) => name));
        } else reasons.add("dynamic or external mod path");
      }
      if (fields.has("getModPaths") && !namedTargets.length) notes.add("fixed default mod path");
      registrations.push({
        id, name: typeof displayName === "string" ? displayName.replace(/\s+/g, " ").trim() : null,
        nexusDomain, executable, modFolder, requiredFiles, storeIds: stores,
        installRules, namedTargets,
      });
    }
  }
  if (registrations.length !== 1) {
    reasons.add("multiple or unresolved registrations");
    if (installers.length) reasons.add("custom installer");
    if (modTypes.length) reasons.add("mod types");
    if (frameworkCalls.length) reasons.add("extension dependency");
    if (setups.length) reasons.add("setup steps");
  } else {
    const game = registrations[0];
    if (installers.length && modTypes.length) reasons.add("installer and mod type interaction");
    if (reasons.has("registry lookup") && game.storeIds.steam.length) {
      reasons.delete("registry lookup");
      notes.add("Steam and manual discovery only");
    }
    for (const node of installers) {
      const rule = compiler.installRule(node.arguments, game.id);
      if (rule) game.installRules.push(rule);
      else reasons.add("custom installer");
    }
    for (const node of modTypes) {
      const type = compiler.modType(node.arguments, game.id);
      if (!type) reasons.add("mod types");
      else {
        const existing = game.namedTargets.find(({ name }) => name === type.name);
        if (!existing) game.namedTargets.push({ name: type.name, location: type.location });
        else if (JSON.stringify(existing.location) !== JSON.stringify(type.location)) reasons.add("conflicting mod type paths");
        game.installRules.push(type.rule);
      }
    }
    if (setups.some((setup) => ![game.modFolder, ...game.namedTargets.map(({ location }) => location[1])]
        .some((folder) => compiler.mkdirOnly(setup, folder)))) reasons.add("setup steps");
    if (frameworkCalls.length) {
      if (game.modFolder?.toLowerCase() === "bepinex/plugins" && !installers.length && !modTypes.length
          && frameworkCalls.includes("bepinexAddGame") && frameworkCalls.includes("requireExtension")) {
        game.installRules.push(
          { priority: 10, match: ["TopFolder", "BepInEx"], target: ["GameRoot", "."], strip: ["None"] },
          { priority: 10, match: ["TopFolder", "plugins"], target: ["ModDir", "."], strip: ["Through", "plugins"], framework: "BepInEx" },
          { priority: 10, match: ["FileName", "winhttp.dll"], target: ["GameRoot", "."], strip: ["FileParent"] },
          { priority: 10, match: ["FileName", "doorstop_config.ini"], target: ["GameRoot", "."], strip: ["FileParent"] },
          { priority: 20, match: ["Extension", "dll"], target: ["ModDir", "."], strip: ["None"], framework: "BepInEx" },
        );
        notes.add("BepInEx prerequisite check");
      } else reasons.add("extension dependency");
    }
    game.installRules.sort((left, right) => left.priority - right.priority);
  }
  const simple = reasons.size === 0;
  const low = [...reasons].some((reason) => [
    "custom installer", "mod types", "load order", "custom deployment", "external extension stub",
    "dynamic or external mod path", "extension dependency",
  ].includes(reason));
  return {
    extension, author,
    confidence: simple ? "high" : low ? "low" : "medium", simple,
    reasons: simple ? [registrations[0].installRules.length ? "static install rules"
      : "fixed mod path and Windows executable with standard deployment", ...notes] : [...reasons].sort(),
    registrations,
  };
}

export function scan(vortexRoot) {
  const dir = path.resolve(vortexRoot, "extensions/games");
  return readdirSync(dir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name.startsWith("game-"))
    .map((entry) => entry.name).sort().map((extension) => scanExtension(dir, extension));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 3) throw new Error("Usage: node tools/vortex-import/scan.mjs <Vortex checkout>");
  console.log(JSON.stringify(scan(process.argv[2]), null, 2));
}
