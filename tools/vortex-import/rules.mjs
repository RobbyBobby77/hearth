import ts from "../../app/node_modules/typescript/lib/typescript.js";

function unwrap(node) {
  while (node && (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)
      || ts.isAwaitExpression(node))) node = node.expression;
  return node;
}

export function staticRules({ read, resolve, properties, relativePath }) {
  const direct = (node) => {
    node = unwrap(node);
    return node && ts.isIdentifier(node) ? unwrap(resolve(node)) : node;
  };
  const fn = (node) => {
    node = direct(node);
    return node && (ts.isArrowFunction(node) || ts.isFunctionExpression(node)
      || ts.isFunctionDeclaration(node) || ts.isMethodDeclaration(node)) ? node : undefined;
  };
  const text = (node) => node?.getText();
  const call = (node, name) => node && ts.isCallExpression(node)
    && (name === undefined || text(node.expression) === name) ? node : undefined;
  function body(fn, allowExpressionStatement = false) {
    const node = fn?.body;
    if (!node) return undefined;
    if (!ts.isBlock(node)) return unwrap(node);
    const [stmt] = node.statements;
    if (node.statements.length !== 1) return undefined;
    if (ts.isReturnStatement(stmt) || allowExpressionStatement && ts.isExpressionStatement(stmt)) {
      return unwrap(stmt.expression);
    }
  }
  function gamePath(node, roots = []) {
    if (roots.includes(text(node))) return ".";
    const join = call(node, "path.join") ?? call(node, "join");
    if (!join || !roots.includes(text(join.arguments[0]))) return null;
    const parts = join.arguments.slice(1).map(read);
    if (!parts.every((part) => typeof part === "string" && relativePath(part) === part.replaceAll("\\", "/"))) {
      return null;
    }
    return relativePath(parts.join("/") || ".");
  }
  function mkdirOnly(node, parent, depth = 0) {
    const setup = fn(node);
    if (!setup || setup.parameters.length !== 1 || depth > 2) return false;
    const discovery = text(setup.parameters[0].name);
    const root = discovery + ".path";
    const action = call(body(setup, true));
    if (!action) return false;
    if (!["fs.ensureDirAsync", "fs.ensureDirWritableAsync", "fs.mkdirAsync"].includes(text(action.expression))) {
      return action.arguments.length === 1 && text(action.arguments[0]) === discovery
        && mkdirOnly(action.expression, parent, depth + 1);
    }
    const [destination, callback] = action.arguments;
    if (action.arguments.length > 2 || callback && text(body(fn(callback))) !== "Promise.resolve()") return false;
    const folder = gamePath(destination, [root]);
    return folder && folder !== "." && [parent, "BepInEx"].includes(folder);
  }
  const promised = (node) => {
    const wrapped = call(node, "Promise.resolve");
    return wrapped?.arguments.length === 1 ? unwrap(wrapped.arguments[0]) : node;
  };
  const strictEquality = (node) => node && ts.isBinaryExpression(node)
    && node.operatorToken.kind === ts.SyntaxKind.EqualsEqualsEqualsToken;
  function matcher(node, file) {
    node = unwrap(node);
    const invocation = call(node);
    if (invocation?.arguments.length === 1 && ts.isPropertyAccessExpression(invocation.expression)) {
      const { name, expression } = invocation.expression;
      const suffix = read(invocation.arguments[0]);
      if (name.text === "endsWith" && text(expression) === file && /^\.[a-z0-9]+$/i.test(suffix ?? "")) {
        return ["Extension", suffix.slice(1).toLowerCase()];
      }
      const folder = typeof suffix === "string" && suffix.match(/^([^/\\]+)[/\\]$/)?.[1];
      if (name.text === "startsWith" && text(expression) === file && folder && relativePath(folder) === folder) {
        return ["TopFolder", folder];
      }
    }
    if (!strictEquality(node)) return undefined;
    const value = read(node.right);
    if (typeof value !== "string") return undefined;
    const left = call(node.left, `path.extname(${file}).toLowerCase`)
      || call(node.left, `path.basename(${file}).toLowerCase`) ? node.left.expression.expression : node.left;
    if (text(left) === `path.extname(${file})` && /^\.[a-z0-9]+$/i.test(value)) {
      return ["Extension", value.slice(1).toLowerCase()];
    }
    if (text(left) === `path.basename(${file})` && relativePath(value) === value && !value.includes("/") && value !== ".") {
      return ["FileName", value];
    }
  }
  const fileMethod = (node, name, files) => {
    const method = call(node);
    return method?.arguments.length === 1 && ts.isPropertyAccessExpression(method.expression)
      && method.expression.name.text === name && text(method.expression.expression) === files
      ? fn(method.arguments[0]) : undefined;
  };
  function accepts(node, files, gameParam, gameId) {
    node = unwrap(node);
    if (node && ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken) {
      if (!strictEquality(node.left) || text(node.left.left) !== gameParam || read(node.left.right) !== gameId) return undefined;
      return accepts(node.right, files, undefined, gameId);
    }
    if (node && ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.ExclamationEqualsEqualsToken
        && text(node.right) === "undefined") {
      const selection = fileMethod(node.left, "find", files);
      if (selection?.parameters.length === 1) return matcher(body(selection), text(selection.parameters[0].name));
    }
    const selection = fileMethod(node, "some", files);
    if (selection?.parameters.length === 1) return matcher(body(selection), text(selection.parameters[0].name));
  }
  function instructions(node) {
    node = promised(node);
    if (!node || !ts.isObjectLiteralExpression(node) || node.properties.length !== 1) return undefined;
    return properties(node).get("instructions");
  }
  function tokens(source) {
    const scanner = ts.createScanner(ts.ScriptTarget.Latest, true, ts.LanguageVariant.Standard, source);
    const result = [];
    while (scanner.scan() !== ts.SyntaxKind.EndOfFileToken) result.push(scanner.getTokenText());
    return result.join(" ");
  }
  const sameTokens = (node, expected) => tokens(text(node) ?? "") === tokens(expected);

  // Older bundled extensions share this installer. Each matching asset is
  // flattened. Extra non-document payloads need a manual choice in Hearth.
  function legacyExtension(test, install, gameId) {
    const testStmts = test?.body && ts.isBlock(test.body) ? [...test.body.statements] : [];
    const installStmts = install?.body && ts.isBlock(install.body) ? [...install.body.statements] : [];
    if (![2, 3].includes(testStmts.length) || installStmts.length !== 6) return undefined;
    const support = testStmts[0];
    if (!ts.isVariableStatement(support) || support.declarationList.declarations.length !== 1) return undefined;
    const decl = support.declarationList.declarations[0];
    if (text(decl.name) !== "supported") return undefined;
    const match = accepts(decl.initializer, text(test.parameters[0]?.name), text(test.parameters[1]?.name), gameId);
    if (match?.[0] !== "Extension" || !sameTokens(testStmts.at(-1),
      "return Promise.resolve({supported, requiredFiles: [],});")) return undefined;
    if (testStmts.length === 3 && !sameTokens(testStmts[1],
      'if (supported && files.find((file) => path.basename(file).toLowerCase() === "moduleconfig.xml" && path.basename(path.dirname(file)).toLowerCase() === "fomod",)) { supported = false; }')) return undefined;
    const first = installStmts[0];
    if (!ts.isVariableStatement(first) || first.declarationList.declarations.length !== 1) return undefined;
    const asset = first.declarationList.declarations[0];
    if (text(asset.name) !== "modFile") return undefined;
    const find = fileMethod(asset.initializer, "find", text(install.parameters[0]?.name));
    if (JSON.stringify(matcher(body(find), text(find?.parameters[0]?.name))) !== JSON.stringify(match)) return undefined;
    const expected = [
      "const idx = modFile.indexOf(path.basename(modFile));",
      "const rootPath = path.dirname(modFile);",
      "const filtered = files.filter((file) => file.indexOf(rootPath) !== -1 && !file.endsWith(path.sep),);",
      'const instructions = filtered.map((file) => { return {type: "copy", source: file, destination: path.join(file.substr(idx)),}; });',
      "return Promise.resolve({ instructions });",
    ];
    // Prettier and source quoting do not change the syntax.
    const normalized = (s) => tokens(s).replaceAll("'copy'", '"copy"').replaceAll(" , )", " )").replaceAll(" , }", " }");
    if (expected.every((pattern, i) => normalized(pattern) === normalized(text(installStmts[i + 1])))) {
      return { match, target: ["ModDir", "."], strip: ["FileParent"] };
    }
  }

  function installRule(args, gameId) {
    const [id, order, testNode, installNode] = args;
    if (args.length !== 4 || typeof read(id) !== "string") return undefined;
    const priority = read(order);
    if (!Number.isInteger(priority) || priority < 0 || priority > 0xffffffff) return undefined;
    const test = fn(testNode);
    const install = fn(installNode);
    const legacy = legacyExtension(test, install, gameId);
    if (legacy) return { priority, ...legacy };
    const testBody = promised(body(test));
    if (!test?.parameters.length || !testBody || !ts.isObjectLiteralExpression(testBody)) return undefined;
    const testFields = properties(testBody);
    const required = read(testFields.get("requiredFiles"));
    if (testBody.properties.length !== 2 || !Array.isArray(required) || required.length) return undefined;
    const match = accepts(testFields.get("supported"), text(test.parameters[0].name), text(test.parameters[1]?.name), gameId);
    if (!match || !install?.parameters.length) return undefined;
    const copies = call(instructions(body(install)));
    if (!copies || copies.arguments.length !== 1 || !ts.isPropertyAccessExpression(copies.expression)
        || copies.expression.name.text !== "map") return undefined;
    const filter = fileMethod(copies.expression.expression, "filter", text(install.parameters[0].name));
    const map = fn(copies.arguments[0]);
    if (filter?.parameters.length !== 1 || map?.parameters.length !== 1) return undefined;
    const filtered = matcher(body(filter), text(filter.parameters[0].name));
    if (JSON.stringify(filtered) !== JSON.stringify(match)) return undefined;
    const copy = body(map);
    if (!copy || !ts.isObjectLiteralExpression(copy) || copy.properties.length !== 3) return undefined;
    const fields = properties(copy);
    const file = text(map.parameters[0].name);
    if (read(fields.get("type")) !== "copy" || text(fields.get("source")) !== file) return undefined;
    const location = destination(fields.get("destination"), file, match);
    if (!location) return undefined;
    return { priority, match, ...location };
  }
  function destination(node, file, match) {
    const join = call(node, "path.join");
    const parts = join ? [...join.arguments] : [node];
    const tail = parts.pop();
    const strip = text(tail) === file ? ["None"]
      : text(tail) === `path.basename(${file})` ? ["FileParent"]
      : match[0] === "TopFolder" && sameTokens(tail, `${file}.split(path.sep).slice(1).join(path.sep)`)
        ? ["Through", match[1]] : undefined;
    const prefix = parts.map(read);
    if (!strip || !prefix.every((part) => typeof part === "string" && relativePath(part))) return undefined;
    const target = relativePath(prefix.join("/") || ".");
    return target ? { target: ["ModDir", target], strip } : undefined;
  }
  function modType(args, gameId) {
    const [type, order, applies, pathNode, testNode] = args;
    const name = read(type);
    const priority = read(order);
    const predicate = fn(applies);
    const check = body(predicate);
    if (args.length !== 5 || typeof name !== "string" || !name || !Number.isInteger(priority)
        || priority < 0 || priority > 0xffffffff || !strictEquality(check)
        || text(check.left) !== text(predicate.parameters[0]?.name) || read(check.right) !== gameId) return undefined;
    const pathFn = fn(pathNode);
    let folder = gamePath(body(pathFn), [text(pathFn?.parameters[0]?.name), "discovery.path"].filter(Boolean));
    // Vortex commonly retrieves discovery from its store using the game id.
    const statements = pathFn?.body && ts.isBlock(pathFn.body) ? pathFn.body.statements : [];
    if (!folder && statements.length === 3 && pathFn.parameters.length === 1) {
      const game = text(pathFn.parameters[0].name);
      const [first, second, result] = statements;
      const declarations = [first, second].map((stmt) => ts.isVariableStatement(stmt)
        && stmt.declarationList.declarations.length === 1 ? stmt.declarationList.declarations[0] : undefined);
      const [state, discovery] = declarations;
      if (text(state?.name) === "state" && text(state.initializer) === "context.api.store.getState()"
          && text(discovery?.name) === "discovery"
          && text(discovery.initializer) === `state.settings.gameMode.discovered[${game}.id]`
          && ts.isReturnStatement(result)) folder = gamePath(result.expression, ["discovery.path"]);
    }
    if (!folder) return undefined;
    const detector = fn(testNode);
    const list = text(detector?.parameters[0]?.name);
    const condition = promised(body(detector));
    const find = condition && ts.isBinaryExpression(condition)
      && condition.operatorToken.kind === ts.SyntaxKind.ExclamationEqualsEqualsToken
      && text(condition.right) === "undefined" ? fileMethod(condition.left, "find", list)
      : fileMethod(condition, "some", list);
    const item = text(find?.parameters[0]?.name);
    const expression = body(find);
    if (!item || !expression || !ts.isBinaryExpression(expression)
        || expression.operatorToken.kind !== ts.SyntaxKind.AmpersandAmpersandToken
        || !strictEquality(expression.left) || text(expression.left.left) !== item + ".type"
        || read(expression.left.right) !== "copy") return undefined;
    const match = matcher(expression.right, item + ".destination") ?? matcher(expression.right, item + ".source");
    if (!match) return undefined;
    if (match[0] === "FileName") match[0] = "MarkerFile";
    return { name, location: ["GameRoot", folder], rule: { priority, match, target: ["ModType", name], strip: ["None"] } };
  }
  function modPaths(node) {
    const get = fn(node);
    const destinations = body(get);
    if (get?.parameters.length !== 1 || !destinations || !ts.isObjectLiteralExpression(destinations)) return undefined;
    const fields = properties(destinations);
    if (fields.size !== destinations.properties.length) return undefined;
    const locations = [...fields].map(([name, node]) => ({
      name, location: ["GameRoot", gamePath(node, [text(get.parameters[0].name)])],
    }));
    if (locations.every((entry) => entry.location[1])) return locations;
  }
  return { mkdirOnly, installRule, modType, modPaths };
}
