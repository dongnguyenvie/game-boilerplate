import assert from 'node:assert/strict';
import test from 'node:test';
import { sandbox } from './sandbox.mjs';

// check:schema-names must pass on a good fixture and fail on a
// deliberately broken one. check:structure has its own file.

function schemas(files) {
  const sb = sandbox();
  for (const [f, t] of Object.entries(files)) sb.write(`apps/rust-api/crates/${f}`, t);
  try {
    return sb.run('check_schema_names', 'check-schema-names.mjs');
  } finally {
    sb.done();
  }
}
const schema = (name, attr = '') => `#[derive(Debug, ToSchema)]\n${attr}pub struct ${name} {\n    pub id: u32,\n}\n`;

test('check:schema-names passes without a collision and counts schemas', () => {
  const r = schemas({ 'modules/a/src/a.rs': schema('A'), 'modules/b/src/b.rs': schema('B') });
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /2 OpenAPI schema name\(s\), no collision/);
});

test('check:schema-names fails on two types with one name, and on an alias collision', () => {
  let r = schemas({ 'modules/a/src/a.rs': schema('Page'), 'modules/b/src/b.rs': schema('Page') });
  assert.equal(r.status, 1);
  assert.match(r.out, /Page: .*a\.rs:\d+, .*b\.rs:\d+/);
  r = schemas({
    'modules/a/src/a.rs': schema('A'),
    'modules/b/src/b.rs': schema('Other', '#[schema(as = a::A)]\n'),
  });
  assert.equal(r.status, 1);
  assert.match(r.out, /- A:/);
  // An alias that separates two same-named types is not a collision.
  r = schemas({
    'modules/a/src/a.rs': schema('Page'),
    'modules/b/src/b.rs': schema('Page', '#[schema(as = BPage)]\n'),
  });
  assert.equal(r.status, 0, r.out);
});
