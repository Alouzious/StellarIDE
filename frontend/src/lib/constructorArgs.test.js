// Run with: npm test
import test from 'node:test'
import assert from 'node:assert/strict'
import { Buffer } from 'node:buffer'
import { Address, scValToNative, xdr } from '@stellar/stellar-sdk'
import { buildConstructorArgs, parseConstructorValue, readConstructor } from './constructorArgs.js'

const ACCOUNT = 'GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7'
const CONTRACT = 'CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC'

const T = xdr.ScSpecTypeDef
const vecOf = (elementType) => T.scSpecTypeVec(new xdr.ScSpecTypeVec({ elementType }))
const optionOf = (valueType) => T.scSpecTypeOption(new xdr.ScSpecTypeOption({ valueType }))
const bytesN = (n) => T.scSpecTypeBytesN(new xdr.ScSpecTypeBytesN({ n }))
const mapOf = (keyType, valueType) => T.scSpecTypeMap(new xdr.ScSpecTypeMap({ keyType, valueType }))

function specFunction(name, inputs) {
  return xdr.ScSpecEntry.scSpecEntryFunctionV0(
    new xdr.ScSpecFunctionV0({
      doc: '',
      name,
      inputs: inputs.map(([inputName, type]) => new xdr.ScSpecFunctionInputV0({ doc: '', name: inputName, type })),
      outputs: [],
    })
  )
}

// The smallest WASM file that carries a contract interface: the header and one
// custom section named `contractspecv0`.
function wasmWith(entries) {
  const payload = Buffer.concat(entries.map((entry) => entry.toXDR()))
  const name = Buffer.from('contractspecv0')
  const body = Buffer.concat([Buffer.from([name.length]), name, payload])
  const length = []
  let rest = body.length
  do {
    const byte = rest & 0x7f
    rest >>>= 7
    length.push(rest ? byte | 0x80 : byte)
  } while (rest)
  return new Uint8Array(Buffer.concat([Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 0, ...length]), body]))
}

function constructorOf(inputs) {
  return readConstructor(wasmWith([specFunction('hello', []), specFunction('__constructor', inputs)]))
}

const xdrOf = (scVal) => scVal.toXDR('base64')

test('a contract without a constructor has no parameters', () => {
  const info = readConstructor(wasmWith([specFunction('hello', [['to', T.scSpecTypeSymbol()]])]))
  assert.equal(info.error, null)
  assert.deepEqual(info.params, [])
  assert.deepEqual(buildConstructorArgs(info, {}), { ok: true, errors: {}, scVals: [], cliArgs: [] })
})

test('nothing to read gives no parameters, and bad bytes give an error', () => {
  assert.deepEqual(readConstructor(null).params, [])
  assert.equal(readConstructor(null).error, null)
  assert.match(readConstructor(new Uint8Array([1, 2, 3])).error, /Could not read/)
})

test('the WASM can be given as base64', () => {
  const wasm = wasmWith([specFunction('__constructor', [['admin', T.scSpecTypeAddress()]])])
  const info = readConstructor(Buffer.from(wasm).toString('base64'))
  assert.deepEqual(info.params.map((p) => [p.name, p.type.label]), [['admin', 'Address']])
})

test('parameters keep their order, names and types', () => {
  const info = constructorOf([
    ['depositor', T.scSpecTypeAddress()],
    ['recipient', T.scSpecTypeAddress()],
    ['amount', T.scSpecTypeI128()],
    ['signers', vecOf(T.scSpecTypeAddress())],
    ['threshold', T.scSpecTypeU32()],
    ['salt', bytesN(32)],
    ['memo', optionOf(T.scSpecTypeString())],
  ])
  assert.deepEqual(
    info.params.map((p) => [p.name, p.type.label]),
    [
      ['depositor', 'Address'],
      ['recipient', 'Address'],
      ['amount', 'i128'],
      ['signers', 'Vec<Address>'],
      ['threshold', 'u32'],
      ['salt', 'BytesN<32>'],
      ['memo', 'Option<String>'],
    ]
  )
})

test('an admin address becomes an address value and plain CLI text', () => {
  const info = constructorOf([['admin', T.scSpecTypeAddress()]])
  const built = buildConstructorArgs(info, { admin: `  ${ACCOUNT} ` })
  assert.equal(built.ok, true)
  assert.equal(xdrOf(built.scVals[0]), xdrOf(new Address(ACCOUNT).toScVal()))
  assert.deepEqual(built.cliArgs, [{ name: 'admin', value: ACCOUNT }])

  const forContract = buildConstructorArgs(info, { admin: CONTRACT })
  assert.equal(xdrOf(forContract.scVals[0]), xdrOf(new Address(CONTRACT).toScVal()))
})

test('the escrow arguments', () => {
  const info = constructorOf([
    ['depositor', T.scSpecTypeAddress()],
    ['recipient', T.scSpecTypeAddress()],
    ['amount', T.scSpecTypeI128()],
  ])
  const built = buildConstructorArgs(info, { depositor: ACCOUNT, recipient: CONTRACT, amount: '0100' })
  assert.equal(built.ok, true)
  assert.deepEqual(built.scVals.map(scValToNative), [ACCOUNT, CONTRACT, 100n])
  assert.equal(built.scVals[2].switch().name, 'scvI128')
  assert.deepEqual(built.cliArgs, [
    { name: 'depositor', value: ACCOUNT },
    { name: 'recipient', value: CONTRACT },
    { name: 'amount', value: '100' },
  ])
})

test('the multisig arguments, with the signers as lines or as JSON', () => {
  const info = constructorOf([
    ['signers', vecOf(T.scSpecTypeAddress())],
    ['threshold', T.scSpecTypeU32()],
  ])
  const expectedCli = [
    { name: 'signers', value: `["${ACCOUNT}","${CONTRACT}"]` },
    { name: 'threshold', value: '2' },
  ]
  for (const signers of [`${ACCOUNT}\n${CONTRACT}`, `${ACCOUNT}, ${CONTRACT}`, `["${ACCOUNT}", "${CONTRACT}"]`]) {
    const built = buildConstructorArgs(info, { signers, threshold: '2' })
    assert.equal(built.ok, true, signers)
    assert.deepEqual(built.scVals.map(scValToNative), [[ACCOUNT, CONTRACT], 2])
    assert.equal(built.scVals[1].switch().name, 'scvU32')
    assert.deepEqual(built.cliArgs, expectedCli)
  }
})

test('a value is required, and a mistake names the problem', () => {
  const info = constructorOf([
    ['admin', T.scSpecTypeAddress()],
    ['amount', T.scSpecTypeI128()],
    ['signers', vecOf(T.scSpecTypeAddress())],
  ])
  const empty = buildConstructorArgs(info, {})
  assert.equal(empty.ok, false)
  assert.deepEqual(empty.scVals, [])
  assert.deepEqual(empty.cliArgs, [])
  assert.deepEqual(Object.keys(empty.errors), ['admin', 'amount', 'signers'])

  const wrong = buildConstructorArgs(info, {
    admin: `${ACCOUNT.slice(0, -1)}A`,
    amount: '1.5',
    signers: `${ACCOUNT}, nobody`,
  })
  assert.match(wrong.errors.admin, /valid account/)
  assert.match(wrong.errors.amount, /whole number/)
  assert.match(wrong.errors.signers, /^Item 2:/)
})

test('whole numbers are checked against the range of their type', () => {
  const cases = [
    [T.scSpecTypeU32(), '4294967295', '4294967296'],
    [T.scSpecTypeU32(), '0', '-1'],
    [T.scSpecTypeI32(), '-2147483648', '-2147483649'],
    [T.scSpecTypeU64(), '18446744073709551615', '18446744073709551616'],
    [T.scSpecTypeI64(), '-9223372036854775808', '9223372036854775808'],
    [T.scSpecTypeU128(), (2n ** 128n - 1n).toString(), (2n ** 128n).toString()],
    [T.scSpecTypeI128(), (-(2n ** 127n)).toString(), (2n ** 127n).toString()],
    [T.scSpecTypeU256(), (2n ** 256n - 1n).toString(), (2n ** 256n).toString()],
    [T.scSpecTypeI256(), (-(2n ** 255n)).toString(), (2n ** 255n).toString()],
  ]
  for (const [type, inRange, outOfRange] of cases) {
    const info = constructorOf([['n', type]])
    const good = buildConstructorArgs(info, { n: inRange })
    assert.equal(good.ok, true, `${inRange} was refused`)
    assert.equal(scValToNative(good.scVals[0]).toString(), inRange)
    assert.deepEqual(good.cliArgs, [{ name: 'n', value: inRange }])
    assert.match(buildConstructorArgs(info, { n: outOfRange }).errors.n, /Out of range/)
  }
  const info = constructorOf([['n', T.scSpecTypeU32()]])
  for (const text of ['1e3', '0x10', '1 000', '+5', 'ten']) {
    assert.match(buildConstructorArgs(info, { n: text }).errors.n, /whole number/, text)
  }
})

test('text, symbols, booleans and bytes', () => {
  const info = constructorOf([
    ['name', T.scSpecTypeString()],
    ['symbol', T.scSpecTypeSymbol()],
    ['active', T.scSpecTypeBool()],
    ['data', T.scSpecTypeBytes()],
    ['hash', bytesN(4)],
  ])
  const built = buildConstructorArgs(info, {
    name: 'Example "Token" 123',
    symbol: 'EXT',
    active: 'true',
    data: '0x0A1b',
    hash: 'deadbeef',
  })
  assert.equal(built.ok, true)
  assert.deepEqual(built.scVals.map((v) => v.switch().name), ['scvString', 'scvSymbol', 'scvBool', 'scvBytes', 'scvBytes'])
  assert.equal(scValToNative(built.scVals[0]), 'Example "Token" 123')
  assert.equal(scValToNative(built.scVals[1]), 'EXT')
  assert.equal(scValToNative(built.scVals[2]), true)
  assert.deepEqual([...scValToNative(built.scVals[3])], [0x0a, 0x1b])
  assert.deepEqual([...scValToNative(built.scVals[4])], [0xde, 0xad, 0xbe, 0xef])
  assert.deepEqual(built.cliArgs, [
    { name: 'name', value: 'Example "Token" 123' },
    { name: 'symbol', value: 'EXT' },
    { name: 'active', value: 'true' },
    { name: 'data', value: '"0a1b"' },
    { name: 'hash', value: '"deadbeef"' },
  ])

  assert.match(buildConstructorArgs(info, { symbol: 'has space' }).errors.symbol, /Symbol/)
  assert.match(buildConstructorArgs(info, { active: 'yes' }).errors.active, /true or false/)
  assert.match(buildConstructorArgs(info, { data: 'xyz' }).errors.data, /hex/)
  assert.match(buildConstructorArgs(info, { hash: 'dead' }).errors.hash, /exactly 4 bytes/)
  assert.match(buildConstructorArgs(info, { name: 'two\nlines' }).errors.name, /Line breaks/)
})

test('text the CLI would read as JSON is sent in JSON quotes', () => {
  const info = constructorOf([
    ['name', T.scSpecTypeString()],
    ['symbol', T.scSpecTypeSymbol()],
  ])
  const cases = [
    ['123', '"123"'],
    ['true', '"true"'],
    ['null', '"null"'],
    [' 42 ', '" 42 "'],
    ['"hi"', '"\\"hi\\""'],
    ['{"a":1}', '"{\\"a\\":1}"'],
    ['[1]', '"[1]"'],
    ['1e3', '"1e3"'],
    ['hello world', 'hello world'],
    ['say "hi"', 'say "hi"'],
    ['12abc', '12abc'],
    ['C:\\path', 'C:\\path'],
    ['-x', '-x'],
  ]
  for (const [typed, sent] of cases) {
    const built = buildConstructorArgs(info, { name: typed, symbol: 'EXT' })
    assert.equal(scValToNative(built.scVals[0]), typed)
    assert.equal(built.cliArgs[0].value, sent, typed)
  }
  for (const [typed, sent] of [['123', '"123"'], ['true', '"true"'], ['null', '"null"'], ['a1', 'a1']]) {
    const built = buildConstructorArgs(info, { name: 'x', symbol: typed })
    assert.equal(scValToNative(built.scVals[1]), typed)
    assert.equal(built.cliArgs[1].value, sent, typed)
  }
})

test('an optional text can be none, empty or the text null', () => {
  const info = constructorOf([['memo', optionOf(T.scSpecTypeString())]])
  const none = buildConstructorArgs(info, { memo: '' })
  assert.equal(none.scVals[0].switch().name, 'scvVoid')
  assert.deepEqual(none.cliArgs, [])
  const empty = buildConstructorArgs(info, { memo: '""' })
  assert.equal(empty.scVals[0].switch().name, 'scvString')
  assert.equal(scValToNative(empty.scVals[0]), '')
  assert.deepEqual(empty.cliArgs, [{ name: 'memo', value: '""' }])
  // The CLI reads a bare null as "no value", so the text null goes in JSON quotes
  const word = buildConstructorArgs(info, { memo: 'null' })
  assert.equal(scValToNative(word.scVals[0]), 'null')
  assert.deepEqual(word.cliArgs, [{ name: 'memo', value: '"null"' }])
})

test('an optional value is sent to the CLI as JSON', () => {
  const info = constructorOf([
    ['owner', optionOf(T.scSpecTypeAddress())],
    ['memo', optionOf(T.scSpecTypeString())],
    ['tag', optionOf(T.scSpecTypeSymbol())],
    ['salt', optionOf(bytesN(4))],
    ['open', optionOf(T.scSpecTypeBool())],
    ['limit', optionOf(T.scSpecTypeU32())],
    ['cap', optionOf(T.scSpecTypeU128())],
    ['floor', optionOf(T.scSpecTypeI256())],
  ])
  const max = (2n ** 128n - 1n).toString()
  const min = (-(2n ** 255n)).toString()
  const built = buildConstructorArgs(info, {
    owner: ACCOUNT, memo: 'plain text', tag: 'gold', salt: '0xDEADBEEF', open: 'false', limit: '7', cap: max, floor: min,
  })
  assert.equal(built.ok, true)
  assert.deepEqual(built.cliArgs, [
    { name: 'owner', value: `"${ACCOUNT}"` },
    { name: 'memo', value: '"plain text"' },
    { name: 'tag', value: '"gold"' },
    { name: 'salt', value: '"deadbeef"' },
    { name: 'open', value: 'false' },
    { name: 'limit', value: '7' },
    { name: 'cap', value: max },
    { name: 'floor', value: min },
  ])
  // every one of them is valid JSON, which is what the CLI checks first
  for (const arg of built.cliArgs) assert.doesNotThrow(() => JSON.parse(arg.value), arg.name)
  assert.equal(xdrOf(built.scVals[0]), xdrOf(new Address(ACCOUNT).toScVal()))
  assert.equal(scValToNative(built.scVals[1]), 'plain text')
  assert.equal(scValToNative(built.scVals[6]), 2n ** 128n - 1n)
  assert.equal(scValToNative(built.scVals[7]), -(2n ** 255n))

  const none = buildConstructorArgs(info, {})
  assert.equal(none.ok, true)
  assert.deepEqual(none.cliArgs, [])
  assert.deepEqual(none.scVals.map((v) => v.switch().name), Array(8).fill('scvVoid'))
})

test('text with half of a surrogate pair is refused', () => {
  const info = constructorOf([['name', T.scSpecTypeString()]])
  assert.match(buildConstructorArgs(info, { name: 'a\ud83d' }).errors.name, /cannot be stored/)
  assert.equal(buildConstructorArgs(info, { name: 'a\ud83d\ude00' }).ok, true)
})

test('empty text and an empty list have to be typed on purpose', () => {
  const info = constructorOf([
    ['name', T.scSpecTypeString()],
    ['items', vecOf(T.scSpecTypeU32())],
  ])
  const blank = buildConstructorArgs(info, { name: '', items: ' ' })
  assert.match(blank.errors.name, /Required/)
  assert.match(blank.errors.items, /Required/)

  const explicit = buildConstructorArgs(info, { name: '""', items: '[]' })
  assert.equal(explicit.ok, true)
  assert.equal(scValToNative(explicit.scVals[0]), '')
  assert.deepEqual(scValToNative(explicit.scVals[1]), [])
  assert.deepEqual(explicit.cliArgs, [
    { name: 'name', value: '""' },
    { name: 'items', value: '[]' },
  ])
})

test('an optional argument can be left empty', () => {
  const info = constructorOf([
    ['admin', T.scSpecTypeAddress()],
    ['limit', optionOf(T.scSpecTypeU32())],
  ])
  const without = buildConstructorArgs(info, { admin: ACCOUNT })
  assert.equal(without.ok, true)
  assert.equal(without.scVals[1].switch().name, 'scvVoid')
  assert.deepEqual(without.cliArgs, [{ name: 'admin', value: ACCOUNT }])

  const withLimit = buildConstructorArgs(info, { admin: ACCOUNT, limit: '7' })
  assert.equal(scValToNative(withLimit.scVals[1]), 7)
  assert.deepEqual(withLimit.cliArgs[1], { name: 'limit', value: '7' })
})

test('lists of numbers keep their size in JSON', () => {
  const big = (2n ** 100n).toString()
  const wide = constructorOf([['amounts', vecOf(T.scSpecTypeI128())]])
  const built = buildConstructorArgs(wide, { amounts: `["${big}", "-1", 2]` })
  assert.deepEqual(scValToNative(built.scVals[0]), [2n ** 100n, -1n, 2n])
  assert.deepEqual(built.cliArgs, [{ name: 'amounts', value: `["${big}","-1","2"]` }])

  const narrow = constructorOf([['ids', vecOf(T.scSpecTypeU32())]])
  assert.deepEqual(buildConstructorArgs(narrow, { ids: '1, 2 3' }).cliArgs, [{ name: 'ids', value: '[1,2,3]' }])
  // A JSON number too large to be exact has to be written as text.
  assert.match(parseConstructorValue(wide.params[0], '[12345678901234567890]').error, /in quotes/)
})

test('types the panel cannot fill in are reported, not guessed', () => {
  const info = constructorOf([
    ['admin', T.scSpecTypeAddress()],
    ['limits', mapOf(T.scSpecTypeSymbol(), T.scSpecTypeU32())],
    ['nested', vecOf(vecOf(T.scSpecTypeU32()))],
  ])
  assert.deepEqual(
    info.params.map((p) => [p.type.kind, p.type.label]),
    [
      ['address', 'Address'],
      ['unsupported', 'Map<Symbol, u32>'],
      ['unsupported', 'Vec<Vec<u32>>'],
    ]
  )
  const built = buildConstructorArgs(info, { admin: ACCOUNT, limits: '{}', nested: '[[1]]' })
  assert.equal(built.ok, false)
  assert.match(built.errors.limits, /not supported/)
  assert.match(built.errors.nested, /not supported/)
  assert.deepEqual(built.scVals, [])
})
