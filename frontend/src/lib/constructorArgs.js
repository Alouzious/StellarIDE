import { StrKey, contract } from '@stellar/stellar-sdk'

// A contract's `__constructor` runs once, when the contract is deployed, and its
// arguments have to be sent with the deploy. This module reads the parameters
// from the compiled WASM and turns what the user typed into:
//   - contract values for a wallet deploy (`Operation.createCustomContract`)
//   - text for `stellar contract deploy ... -- --name=value` on the backend
// See https://developers.stellar.org/docs/build/smart-contracts/example-contracts/deployer

const CONSTRUCTOR = '__constructor'
const SYMBOL_PATTERN = /^[a-zA-Z0-9_]{0,32}$/
const HEX_PATTERN = /^([0-9a-fA-F]{2})*$/
// eslint-disable-next-line no-control-regex
const CONTROL_CHARACTER = /[\u0000-\u001f\u007f-\u009f]/
// Half of a surrogate pair on its own: it has no UTF-8 form, so it cannot be stored as typed
const LONE_SURROGATE = /[\uD800-\uDFFF]/u

const INTEGERS = {
  U32: { bits: 32, signed: false },
  I32: { bits: 32, signed: true },
  U64: { bits: 64, signed: false },
  I64: { bits: 64, signed: true },
  U128: { bits: 128, signed: false },
  I128: { bits: 128, signed: true },
  U256: { bits: 256, signed: false },
  I256: { bits: 256, signed: true },
}

function describeType(typeDef) {
  const name = typeDef.switch().name.replace('scSpecType', '')
  if (INTEGERS[name]) {
    return { kind: 'int', label: name.toLowerCase(), ...INTEGERS[name] }
  }
  switch (name) {
    case 'Bool':
      return { kind: 'bool', label: 'bool' }
    case 'Address':
      return { kind: 'address', label: 'Address' }
    case 'String':
      return { kind: 'string', label: 'String' }
    case 'Symbol':
      return { kind: 'symbol', label: 'Symbol' }
    case 'Bytes':
      return { kind: 'bytes', label: 'Bytes' }
    case 'BytesN': {
      const length = typeDef.bytesN().n()
      return { kind: 'bytes', length, label: `BytesN<${length}>` }
    }
    case 'Option': {
      const inner = describeType(typeDef.option().valueType())
      const simple = inner.kind !== 'option' && inner.kind !== 'vec' && inner.kind !== 'unsupported'
      return { kind: simple ? 'option' : 'unsupported', inner, label: `Option<${inner.label}>` }
    }
    case 'Vec': {
      const element = describeType(typeDef.vec().elementType())
      const simple = element.kind !== 'option' && element.kind !== 'vec' && element.kind !== 'unsupported'
      return { kind: simple ? 'vec' : 'unsupported', element, label: `Vec<${element.label}>` }
    }
    case 'Map':
      return {
        kind: 'unsupported',
        label: `Map<${describeType(typeDef.map().keyType()).label}, ${describeType(typeDef.map().valueType()).label}>`,
      }
    case 'Tuple':
      return {
        kind: 'unsupported',
        label: `(${typeDef.tuple().valueTypes().map((t) => describeType(t).label).join(', ')})`,
      }
    case 'Udt':
      return { kind: 'unsupported', label: typeDef.udt().name().toString() }
    default:
      return { kind: 'unsupported', label: name }
  }
}

function decodeBase64(base64) {
  return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0))
}

/**
 * Reads the constructor parameters from compiled contract WASM.
 *
 * @param {Uint8Array|string} wasm - the WASM bytes, or the same bytes as base64
 * @returns {{ spec: object|null, params: Array<{ name: string, type: object, typeDef: object }>, error: string|null }}
 *   `params` is empty when the contract has no constructor or the constructor takes no arguments.
 */
export function readConstructor(wasm) {
  const none = { spec: null, params: [], error: null }
  if (!wasm) return none
  let spec
  try {
    spec = contract.Spec.fromWasm(typeof wasm === 'string' ? decodeBase64(wasm) : wasm)
  } catch {
    return { ...none, error: 'Could not read the contract interface from the compiled WASM' }
  }
  const fn = spec.funcs().find((f) => f.name().toString() === CONSTRUCTOR)
  if (!fn) return { ...none, spec }
  const params = fn.inputs().map((input) => ({
    name: input.name().toString(),
    type: describeType(input.type()),
    typeDef: input.type(),
  }))
  return { spec, params, error: null }
}

// The CLI first tries to read an argument as JSON. Text such as `123`, `true` or
// `"quoted"` would then become a number, a boolean or lose its quotes, so that text
// is sent in JSON quotes. Any other text is sent as it is.
function cliText(text) {
  if (text === '') return '""'
  try {
    JSON.parse(text)
  } catch {
    return text
  }
  return JSON.stringify(text)
}

function parseInteger(text, type) {
  const trimmed = text.trim()
  if (!/^-?[0-9]+$/.test(trimmed)) return { error: 'Enter a whole number' }
  const value = BigInt(trimmed)
  const min = type.signed ? -(2n ** BigInt(type.bits - 1)) : 0n
  const max = type.signed ? 2n ** BigInt(type.bits - 1) - 1n : 2n ** BigInt(type.bits) - 1n
  if (value < min || value > max) return { error: `Out of range for ${type.label}` }
  const digits = value.toString()
  return {
    native: type.bits === 32 ? Number(value) : value,
    cli: digits,
    // In JSON the CLI reads 128 and 256 bit numbers from strings
    json: type.bits > 64 ? JSON.stringify(digits) : digits,
  }
}

// One value that is not a list: returns { native, cli, json } or { error }.
// `cli` is the text for a top-level CLI argument, `json` the same value written as JSON.
function parseSimple(text, type) {
  switch (type.kind) {
    case 'int':
      return parseInteger(text, type)
    case 'bool': {
      const trimmed = text.trim()
      if (trimmed !== 'true' && trimmed !== 'false') return { error: 'Enter true or false' }
      return { native: trimmed === 'true', cli: trimmed, json: trimmed }
    }
    case 'address': {
      const trimmed = text.trim()
      if (!StrKey.isValidEd25519PublicKey(trimmed) && !StrKey.isValidContract(trimmed)) {
        return { error: 'Enter a valid account (G…) or contract (C…) address' }
      }
      return { native: trimmed, cli: trimmed, json: JSON.stringify(trimmed) }
    }
    case 'symbol': {
      const trimmed = text.trim()
      if (!SYMBOL_PATTERN.test(trimmed)) {
        return { error: 'A Symbol has at most 32 letters, digits or underscores' }
      }
      return { native: trimmed, cli: cliText(trimmed), json: JSON.stringify(trimmed) }
    }
    case 'string':
      if (CONTROL_CHARACTER.test(text)) return { error: 'Line breaks and control characters are not supported' }
      if (LONE_SURROGATE.test(text)) return { error: 'This text contains a character that cannot be stored' }
      return { native: text, cli: cliText(text), json: JSON.stringify(text) }
    case 'bytes': {
      const hex = text.trim().replace(/^0x/i, '').toLowerCase()
      if (!HEX_PATTERN.test(hex)) return { error: 'Enter the bytes as hex, for example 0a1b2c' }
      if (type.length !== undefined && hex.length !== type.length * 2) {
        return { error: `Enter exactly ${type.length} bytes (${type.length * 2} hex characters)` }
      }
      const bytes = Uint8Array.from(hex.match(/../g) || [], (pair) => parseInt(pair, 16))
      return { native: bytes, cli: JSON.stringify(hex), json: JSON.stringify(hex) }
    }
    default:
      return { error: `${type.label} is not supported here` }
  }
}

// A text field cannot tell "nothing typed" from "empty text", so empty text is typed as "".
function typedText(text, type) {
  return type.kind === 'string' && text === '""' ? '' : text
}

function splitList(text, elementType) {
  const trimmed = text.trim()
  if (trimmed.startsWith('[')) {
    let parsed
    try {
      parsed = JSON.parse(trimmed)
    } catch {
      return { error: 'This is not a valid JSON list' }
    }
    if (!Array.isArray(parsed)) return { error: 'Enter a list' }
    const items = []
    for (const item of parsed) {
      if (typeof item === 'string') items.push(item)
      else if (typeof item === 'boolean') items.push(String(item))
      else if (typeof item === 'number' && Number.isSafeInteger(item)) items.push(String(item))
      else return { error: 'Write each item as text in quotes, for example ["1", "2"]' }
    }
    return { items }
  }
  if (elementType.kind === 'string') {
    return { error: 'Enter the list as JSON, for example ["first", "second"]' }
  }
  return { items: trimmed.split(/[\s,]+/).filter(Boolean) }
}

/**
 * Checks one typed-in constructor argument.
 *
 * @returns {{ ok: true, omitted: boolean, native: any, cli: string } | { ok: false, error: string }}
 *   `omitted` is true for an `Option` that was left empty.
 */
export function parseConstructorValue(param, text = '') {
  const { type } = param
  if (type.kind === 'unsupported') {
    return { ok: false, error: `${type.label} arguments are not supported here yet. Deploy with the Stellar CLI.` }
  }
  if (type.kind === 'option') {
    if (text.trim() === '') return { ok: true, omitted: true, native: null, cli: '' }
    const inner = parseSimple(typedText(text, type.inner), type.inner)
    if (inner.error) return { ok: false, error: inner.error }
    // The CLI only takes an optional value written as JSON, so an address or a text goes in
    // JSON quotes. A whole number is JSON as it is, and the CLI reads the wide ones unquoted.
    return { ok: true, omitted: false, native: inner.native, cli: type.inner.kind === 'int' ? inner.cli : inner.json }
  }
  if (text.trim() === '') {
    const hint = type.kind === 'string' ? ' (type "" for an empty text)' : type.kind === 'vec' ? ' (type [] for an empty list)' : ''
    return { ok: false, error: `Required${hint}` }
  }
  if (type.kind === 'vec') {
    const list = splitList(text, type.element)
    if (list.error) return { ok: false, error: list.error }
    const parsed = list.items.map((item) => parseSimple(item, type.element))
    const bad = parsed.findIndex((item) => item.error)
    if (bad !== -1) return { ok: false, error: `Item ${bad + 1}: ${parsed[bad].error}` }
    return {
      ok: true,
      omitted: false,
      native: parsed.map((item) => item.native),
      cli: `[${parsed.map((item) => item.json).join(',')}]`,
    }
  }
  const simple = parseSimple(typedText(text, type), type)
  return simple.error ? { ok: false, error: simple.error } : { ok: true, omitted: false, native: simple.native, cli: simple.cli }
}

/**
 * Turns the typed-in values into what the two deploy paths send.
 *
 * @param {{ spec: object|null, params: Array }} constructorInfo - from `readConstructor`
 * @param {Record<string, string>} values - typed-in text by parameter name
 * @returns {{ ok: boolean, errors: Record<string, string>, scVals: Array, cliArgs: Array<{ name: string, value: string }> }}
 *   `scVals` are the `constructorArgs` for `Operation.createCustomContract`.
 *   `cliArgs` are passed to `stellar contract deploy` as `--name=value`.
 */
export function buildConstructorArgs(constructorInfo, values = {}) {
  const errors = {}
  const scVals = []
  const cliArgs = []
  for (const param of constructorInfo?.params || []) {
    const parsed = parseConstructorValue(param, values[param.name] ?? '')
    if (!parsed.ok) {
      errors[param.name] = parsed.error
      continue
    }
    try {
      scVals.push(constructorInfo.spec.nativeToScVal(parsed.native, param.typeDef))
    } catch (err) {
      errors[param.name] = err?.message || 'Invalid value'
      continue
    }
    if (!parsed.omitted) cliArgs.push({ name: param.name, value: parsed.cli })
  }
  const ok = Object.keys(errors).length === 0
  return { ok, errors, scVals: ok ? scVals : [], cliArgs: ok ? cliArgs : [] }
}

export function constructorPlaceholder(type) {
  switch (type.kind) {
    case 'address':
      return 'G… or C…'
    case 'int':
      return type.signed ? 'Whole number' : 'Whole number, 0 or more'
    case 'bool':
      return 'true or false'
    case 'bytes':
      return 'Hex, for example 0a1b2c'
    case 'option':
      return `${constructorPlaceholder(type.inner)} (optional)`
    case 'vec':
      return type.element.kind === 'string' ? '["first", "second"]' : 'One per line, or separated by commas'
    default:
      return ''
  }
}
