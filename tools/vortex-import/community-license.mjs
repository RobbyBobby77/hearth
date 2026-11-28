import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";

const compatible = new Set([
  "GPL-2.0-or-later", "GPL-3.0", "GPL-3.0-only", "GPL-3.0-or-later",
  "MIT", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0", "MPL-2.0", "Unlicense", "ISC",
]);
const recognized = new Set([...compatible, "GPL-2.0", "GPL-2.0-only", "BSD-4-Clause", "CC0-1.0", "LGPL", "AGPL"]);

function identifier(value) {
  if (value === "GPL-2.0+") return "GPL-2.0-or-later";
  if (value === "GPL-3.0+") return "GPL-3.0-or-later";
  return value;
}

function licenseText(text, declared) {
  const spdx = text.match(/^\s*SPDX-License-Identifier:\s*([^\r\n]+)/m)?.[1].trim();
  if (spdx) return identifier(spdx);
  const trimmed = text.trimStart().replace(/^#{1,6}\s+/, "");
  if (/^GNU GENERAL PUBLIC LICENSE\s+Version 3\b/i.test(trimmed)) {
    return /^GPL-3\.0-(only|or-later)$/.test(declared) ? declared : "GPL-3.0";
  }
  if (/^GNU GENERAL PUBLIC LICENSE\s+Version 2\b/i.test(trimmed)) {
    // The GPLv2 template alone grants no permission to choose a later version.
    return declared === "GPL-2.0-or-later" ? declared : "GPL-2.0-only";
  }
  if (/^GNU LESSER GENERAL PUBLIC LICENSE/i.test(trimmed)) return "LGPL";
  if (/^GNU AFFERO GENERAL PUBLIC LICENSE/i.test(trimmed)) return "AGPL";
  if (/^Apache License\s+Version 2\.0\b/i.test(trimmed)) return "Apache-2.0";
  if (/^Mozilla Public License Version 2\.0\b/i.test(trimmed)) return "MPL-2.0";
  if (/Creative Commons Zero|^CC0 1\.0 Universal/i.test(trimmed)) return "CC0-1.0";
  if (/^This is free and unencumbered software released into the public domain/i.test(trimmed)) return "Unlicense";
  if (/\bnon[- ]?commercial\b|for commercial use|advertising materials/i.test(trimmed)) {
    return /advertising materials/i.test(trimmed) ? "BSD-4-Clause" : "license file, SPDX identifier undetermined";
  }
  if (/Permission is hereby granted, free of charge, to any person obtaining a copy/i.test(trimmed)
      && /including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense/i.test(trimmed.replace(/\s+/g, " "))) return "MIT";
  if (/Permission to use, copy, modify, and\/or distribute this software for any purpose with or without fee is hereby granted/i
    .test(trimmed.replace(/\s+/g, " "))) return "ISC";
  if (/Redistribution and use in source and binary forms/i.test(trimmed)
      && /Redistributions of source code must retain/i.test(trimmed)
      && /Redistributions in binary form must reproduce/i.test(trimmed)) {
    return /Neither the name|may be used to endorse/i.test(trimmed) ? "BSD-3-Clause" : "BSD-2-Clause";
  }
  return "license file, SPDX identifier undetermined";
}

export function licenseAt(checkout, folder) {
  for (let current = folder; ; current = path.dirname(current)) {
    let declared;
    try {
      const value = JSON.parse(readFileSync(path.join(current, "package.json"), "utf8").replace(/^\uFEFF/, "")).license;
      if (typeof value === "string" && value.trim()) declared = identifier(value.trim());
    } catch { /* Package metadata is optional. */ }
    const files = readdirSync(current, { withFileTypes: true })
      .filter((file) => (file.isFile() || file.isSymbolicLink()) && /^(?:licen[cs]e|copying)(?:\.(?:md|txt|rst))?$/i.test(file.name));
    if (files.length) {
      const licenses = new Set(files.map((file) => file.isFile()
        ? licenseText(readFileSync(path.join(current, file.name), "utf8"), declared)
        : "license file, SPDX identifier undetermined"));
      return licenses.size === 1 ? [...licenses][0] : "conflicting license files";
    }
    if (declared) return declared === "UNLICENSED" ? "no license found" : declared;
    if (current === checkout) return "no license found";
  }
}

export function licenseStatus(license) {
  if (compatible.has(license)) return null;
  return recognized.has(license) ? "incompatible license" : "needs independent sourcing";
}
