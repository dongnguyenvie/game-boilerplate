import assert from 'node:assert/strict';
import test from 'node:test';
import { sandbox } from '../sandbox.mjs';

// One deliberate break per rule on a stub workspace (with the game rules of
// docs/web-game-boilerplate.md §3.2 and §3.5).
// A crate is { path under crates/, name, deps: [name], dev: [name], src: { file: text }, procMacro }.
// An external crate is an empty path crate outside the workspace root, so `cargo metadata` and
// `cargo tree --offline` resolve it on any machine without a registry cache.
const manifest = (name) => `[package]
name = "${name}"
version = "0.0.0"
edition = "2021"
`;

function workspace(crates) {
  const sb = sandbox();
  const members = crates.map((c) => `"crates/${c.path}"`).join(', ');
  sb.write('apps/rust-api/Cargo.toml', `[workspace]\nresolver = "2"\nmembers = [${members}]\n`);
  for (const c of crates) {
    const up = '../'.repeat(c.path.split('/').length);
    const dep = (names) =>
      (names ?? [])
        .map((n) => {
          const t = crates.find((x) => x.name === n);
          if (t) return `${n} = { path = "${up}${t.path}" }`;
          sb.write(`stubs/${n}/Cargo.toml`, manifest(n));
          sb.write(`stubs/${n}/src/lib.rs`, '');
          // From the crate folder: past crates/<path>, then apps/rust-api.
          return `${n} = { path = "${up}../../../stubs/${n}" }`;
        })
        .join('\n');
    const lib = c.procMacro ? '[lib]\nproc-macro = true\n\n' : '';
    sb.write(
      `apps/rust-api/crates/${c.path}/Cargo.toml`,
      `${manifest(c.name)}\n${lib}[dependencies]\n${dep(c.deps)}\n\n[dev-dependencies]\n${dep(c.dev)}\n`,
    );
    for (const [f, text] of Object.entries(c.src ?? { 'lib.rs': '' })) {
      sb.write(`apps/rust-api/crates/${c.path}/src/${f}`, text);
    }
  }
  return sb;
}

const check = (crates) => {
  const sb = workspace(crates);
  try {
    return sb.run('check_structure', 'check-structure.mjs');
  } finally {
    sb.done();
  }
};

const rejects = (r, text) => {
  assert.equal(r.status, 1, r.out);
  assert.match(r.out, text);
};
const passes = (r) => assert.equal(r.status, 0, r.out);

// ---- The API side -------------------------------------------------------------------------------

const kernel = { path: 'kernel/core', name: 'rb_kernel_core' };
const infra = { path: 'infra/db', name: 'rb_infra_db', deps: ['rb_kernel_core'] };
const users = { path: 'modules/users', name: 'rb_mod_users', deps: ['rb_kernel_core', 'rb_infra_db'] };
const usersPort = {
  path: 'modules/users_port',
  name: 'rb_mod_users_port',
  deps: ['rb_kernel_core', 'serde'],
};
const chats = { path: 'modules/chats', name: 'rb_mod_chats', deps: ['rb_kernel_core'] };
const app = { path: 'app', name: 'rb_app', deps: ['rb_mod_users', 'rb_kernel_core'] };
const bin = { path: 'bins/server', name: 'rb_bin_server', deps: ['rb_app', 'rb_kernel_core'] };
const good = [kernel, infra, users, usersPort, chats, app, bin];
const without = (c) => good.filter((x) => x !== c);

test('a clean workspace passes', () => {
  const r = check(good);
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /check:structure: ok \(7 crates\)/);
});

test('module -> other module crate is reported', () => {
  rejects(
    check([...without(chats), { ...chats, deps: ['rb_kernel_core', 'rb_mod_users'] }]),
    /rb_mod_chats: depends on rb_mod_users\s+\(rule: .*never on another module/,
  );
});

test('module -> other module port is allowed, own port too', () => {
  passes(check([...without(chats), { ...chats, deps: ['rb_kernel_core', 'rb_mod_users_port'] }]));
  passes(check([...without(users), { ...users, deps: ['rb_kernel_core', 'rb_mod_users_port'] }]));
});

test('kernel -> infra, infra -> modules and kernel -> app edges are reported', () => {
  const badKernel = { ...kernel, deps: ['rb_infra_db'] };
  const badInfra = { ...infra, deps: ['rb_kernel_core', 'rb_mod_users'] };
  const r = check([badKernel, badInfra, users, usersPort, chats, app, bin]);
  rejects(r, /rb_kernel_core: depends on rb_infra_db/);
  assert.match(r.out, /rb_infra_db: depends on rb_mod_users/);
  rejects(
    check([{ ...kernel, deps: ['rb_app'] }, infra, users, usersPort, chats, app, bin]),
    /rb_kernel_core: depends on rb_app/,
  );
});

test('port -> module, infra or sqlx/axum is reported', () => {
  for (const [dep, text] of [
    ['rb_mod_chats', /rb_mod_users_port: depends on rb_mod_chats/],
    ['rb_infra_db', /rb_mod_users_port: depends on rb_infra_db/],
    ['sqlx', /rb_mod_users_port: depends on external crate sqlx/],
    ['axum', /rb_mod_users_port: depends on external crate axum/],
  ]) {
    rejects(check([kernel, infra, users, { ...usersPort, deps: ['rb_kernel_core', dep] }, chats, app, bin]), text);
  }
});

test('non-bin -> app and any crate -> bin are reported', () => {
  rejects(
    check([kernel, { ...infra, deps: ['rb_kernel_core', 'rb_app'] }, users, usersPort, chats, app, bin]),
    /rb_infra_db: depends on rb_app\s+\(rule: only bins/,
  );
  rejects(
    check([kernel, infra, users, usersPort, chats, { ...app, deps: ['rb_mod_users', 'rb_bin_server'] }, bin]),
    /rb_app: depends on rb_bin_server\s+\(rule: nothing depends on bins/,
  );
});

test('kernel/testkit in [dependencies] is reported, as a dev-dependency it is allowed', () => {
  const testkit = { path: 'kernel/testkit', name: 'rb_kernel_testkit', deps: ['rb_kernel_core'] };
  rejects(
    check([
      kernel,
      testkit,
      { ...infra, deps: ['rb_kernel_core', 'rb_kernel_testkit'] },
      users,
      usersPort,
      chats,
      app,
      bin,
    ]),
    /rb_infra_db: depends on rb_kernel_testkit in \[dependencies\]/,
  );
  const r = check([kernel, testkit, { ...infra, dev: ['rb_kernel_testkit'] }, users, usersPort, chats, app, bin]);
  assert.equal(r.status, 0, r.out);
  rejects(
    check([kernel, { ...testkit, deps: ['rb_kernel_core', 'rb_mod_users'] }, infra, users, usersPort, chats, app, bin]),
    /rb_kernel_testkit: depends on rb_mod_users/,
  );
  // kernel/platform has the same rule.
  rejects(
    check([
      kernel,
      { path: 'kernel/platform', name: 'rb_kernel_platform', deps: ['rb_mod_users'] },
      infra,
      users,
      usersPort,
      chats,
      app,
      bin,
    ]),
    /rb_kernel_platform: depends on rb_mod_users/,
  );
});

test('crate name or folder naming mismatch is reported', () => {
  rejects(
    check([kernel, { ...infra, name: 'rb_infra_database' }, users, usersPort, chats, app, bin]),
    /rb_infra_database: .*crate name must be rb_infra_db/,
  );
  rejects(
    check([kernel, { path: 'infra/Redis', name: 'rb_infra_Redis' }, users, usersPort, chats, app, bin]),
    /crate folders are snake_case/,
  );
  rejects(
    check([kernel, { path: 'misc/thing', name: 'rb_misc_thing' }, users, usersPort, chats, app, bin]),
    /a crate lives in crates/,
  );
  rejects(
    check([
      kernel,
      infra,
      users,
      usersPort,
      { path: 'modules/orphan_port', name: 'rb_mod_orphan_port', deps: ['rb_kernel_core'] },
      chats,
      app,
      bin,
    ]),
    /needs its module crates\/modules\/orphan/,
  );
  // The sim and game groups take the rb_sim_ / rb_game_ prefixes.
  rejects(check([...good, { path: 'sim/math', name: 'rb_math' }]), /rb_math: .*crate name must be rb_sim_math/);
  rejects(check([...good, { path: 'sim/Math', name: 'rb_sim_Math' }]), /crate folders are snake_case/);
  rejects(
    check([...good, { path: 'game/ticket', name: 'rb_mod_ticket' }]),
    /rb_mod_ticket: .*crate name must be rb_game_ticket/,
  );
});

test('module src layout, layer imports and two operations in one http file are reported', () => {
  const mod = (src) => [kernel, infra, { ...users, src: { 'lib.rs': '', ...src } }, usersPort, chats, app, bin];
  rejects(check(mod({ 'stray.rs': '' })), /src\/stray\.rs\s+\(rule: module src\/ holds lib\.rs/);
  rejects(check(mod({ 'domain/user.rs': 'use sqlx::PgPool;\n' })), /domain imports no layer/);
  rejects(check(mod({ 'domain/user.rs': 'use crate::infra::repo;\n' })), /domain imports no layer/);
  rejects(check(mod({ 'app/create.rs': 'use axum::Json;\n' })), /app never imports axum/);
  rejects(check(mod({ 'infra/repo.rs': 'use crate::http::routes;\n' })), /infra and http never import each other/);
  rejects(check(mod({ 'http/get.rs': 'use crate::infra::repo;\n' })), /infra and http never import each other/);
  rejects(
    check(mod({ 'http/both.rs': '#[utoipa::path(get)]\nfn a() {}\n#[utoipa::path(post)]\nfn b() {}\n' })),
    /both\.rs has 2 operations/,
  );
  rejects(check(mod({ 'http/routes.rs': '#[utoipa::path(get)]\nfn a() {}\n' })), /routes\.rs declares an operation/);
  rejects(check(mod({ 'app/nested/x.rs': '' })), /app\/ is a flat folder/);
  rejects(check(mod({ 'BadName.rs': '' })), /files and modules are snake_case/);
  // A commented import is not an import.
  passes(check(mod({ 'domain/user.rs': '// use sqlx::PgPool;\n' })));
});

test('a sort by a ::text output column and a ::text = ANY filter are reported', () => {
  const mod = (repo) => [
    kernel,
    infra,
    { ...users, src: { 'lib.rs': '', 'infra/repo.rs': repo } },
    usersPort,
    chats,
    app,
    bin,
  ];
  rejects(
    check(mod('const Q: &str = "SELECT id::text AS id, name FROM users ORDER BY id DESC LIMIT $1";\n')),
    /sorts by `id`, a ::text output column/,
  );
  rejects(
    check(mod('const Q: &str = "SELECT DISTINCT ON (user_id) user_id::text FROM sessions ORDER BY user_id";\n')),
    /sorts by `user_id`, a ::text output column/,
  );
  rejects(
    check(mod('const Q: &str = "SELECT 1 FROM user_flags WHERE user_id::text = ANY($1)";\n')),
    /bind a typed array/,
  );
  passes(
    check(
      mod(
        'const Q: &str = "SELECT id::text AS id FROM users WHERE id = ANY($1::uuid[]) \\\n' +
          '    ORDER BY users.created_at DESC, users.id DESC LIMIT $2";\n',
      ),
    ),
  );
});

// ---- The game side (§3.2, §3.5) -----------------------------------------------------------------

const math = { path: 'sim/math', name: 'rb_sim_math' };
const rng = { path: 'sim/rng', name: 'rb_sim_rng' };
const derive = { path: 'sim/contract_derive', name: 'rb_sim_contract_derive', procMacro: true };
const contract = { path: 'sim/contract', name: 'rb_sim_contract', deps: ['rb_sim_contract_derive'] };
const world = { path: 'sim/world', name: 'rb_sim_world', deps: ['rb_sim_math', 'rb_sim_rng'] };
const netcode = { path: 'sim/netcode', name: 'rb_sim_netcode', deps: ['rb_sim_world'] };
const ticket = { path: 'game/ticket', name: 'rb_game_ticket' };
const room = { path: 'game/room', name: 'rb_game_room', deps: ['rb_sim_world'] };
const shard = { path: 'game/shard', name: 'rb_game_shard', deps: ['rb_sim_world', 'rb_game_room'] };
const net = { path: 'game/net', name: 'rb_game_net', deps: ['rb_sim_netcode'] };
const host = { path: 'game/host', name: 'rb_game_host', deps: ['rb_sim_netcode', 'rb_game_room'] };
const gameApp = { path: 'game/app', name: 'rb_game_app', deps: ['rb_game_host', 'rb_infra_cache'] };
const wasm = { path: 'bins/wasm', name: 'rb_bin_wasm', deps: ['rb_sim_netcode'] };
const loadbot = { path: 'bins/loadbot', name: 'rb_bin_loadbot', deps: ['rb_sim_netcode'] };
const contractGen = { path: 'bins/contract_gen', name: 'rb_bin_contract_gen', deps: ['rb_sim_contract'] };
const gameBin = { path: 'bins/game', name: 'rb_bin_game', deps: ['rb_game_app'] };
const sims = [math, rng, derive, contract, world, netcode];
const games = [ticket, room, shard, net, host, gameApp, wasm, loadbot, contractGen, gameBin];
const infraCache = { path: 'infra/cache', name: 'rb_infra_cache', deps: ['rb_kernel_core'] };
const side = [...good, ...sims, ...games, infraCache];
// `list` with the stub `from` replaced by `to`.
const swap = (list, from, to) => list.map((c) => (c === from ? to : c));

test('the game side passes on its own layout', () => {
  const r = check(side);
  passes(r);
  assert.match(r.out, /ok \(24 crates\)/);
});

test('a game crate or game bin without a rule row is reported', () => {
  rejects(
    check([...side, { path: 'game/lobby', name: 'rb_game_lobby' }]),
    /rb_game_lobby: .*unknown game crate: add a GAME_RULES row/,
  );
  // A bin without a GAME_BINS row follows the API bin rule, and may not use a game crate.
  const tool = { path: 'bins/tool', name: 'rb_bin_tool' };
  passes(check([...side, { ...tool, deps: ['rb_app', 'rb_kernel_core'] }]));
  rejects(
    check([...side, { ...tool, deps: ['rb_game_app'] }]),
    /rb_bin_tool: depends on rb_game_app\s+\(rule: the API never uses sim\/\* or game\/\*/,
  );
});

test('sim/* names the allowlisted external crates only, and no dev-dependency outside sim', () => {
  // Read as normal and dev dependencies; `glam` and `syn` are in the allowlists.
  passes(check(swap(side, math, { ...math, deps: ['glam'] })));
  passes(check(swap(side, derive, { ...derive, deps: ['syn'] })));
  rejects(
    check(swap(side, math, { ...math, deps: ['tokio'] })),
    /rb_sim_math: depends on external crate tokio\s+\(rule: sim\/\* allows .* only/,
  );
  rejects(check(swap(side, math, { ...math, deps: ['rand'] })), /rb_sim_math: depends on external crate rand/);
  // The macro toolchain is for the proc-macro crate only.
  rejects(check(swap(side, math, { ...math, deps: ['syn'] })), /rb_sim_math: depends on external crate syn/);
  // A dev-dependency on kernel or infra is refused too (dev-deps are free only for externals).
  rejects(
    check(swap(side, math, { ...math, dev: ['rb_kernel_core'] })),
    /rb_sim_math: depends on rb_kernel_core \(dev\)\s+\(rule: sim\/\* may depend on sim only/,
  );
});

test('sim/* depends on lower layers only (§3.5)', () => {
  // Cargo refuses a cycle, so an upward edge is checked without the edge it reverses.
  rejects(
    check([
      { ...math, deps: ['rb_sim_world'] },
      { ...world, deps: [] },
    ]),
    /rb_sim_math: depends on rb_sim_world\s+\(rule: sim\/\* depends on lower layers only/,
  );
  rejects(
    check([math, rng, { ...netcode, deps: [] }, { ...world, deps: ['rb_sim_netcode'] }]),
    /rb_sim_world: depends on rb_sim_netcode/,
  );
  // A higher layer may skip layers on the way down.
  passes(check(swap(side, netcode, { ...netcode, deps: ['rb_sim_world', 'rb_sim_contract_derive'] })));
  // Layer 0 may use itself (contract takes contract_derive); a dev-dependency follows the rule.
  passes(check(swap(side, contract, { ...contract, dev: ['rb_sim_math', 'glam'] })));
  // A sim folder not listed is layer 1, like world.
  rejects(
    check([...side, { path: 'sim/extra', name: 'rb_sim_extra', deps: ['rb_sim_world'] }]),
    /rb_sim_extra: depends on rb_sim_world/,
  );
  rejects(
    check([...side, { path: 'sim/extra', name: 'rb_sim_extra', deps: ['rb_sim_netcode'] }]),
    /rb_sim_extra: depends on rb_sim_netcode/,
  );
});

test('sim/* sources: no thread, wall clock, HashMap or async; no mul_add or usize in the state', () => {
  const src = (c, text) => check(swap(side, c, { ...c, src: { 'lib.rs': text } }));
  for (const [text, rule] of [
    ['fn f() { std::thread::spawn(|| {}); }\n', /sim\/\* starts no thread/],
    ['fn f() { let t = std::time::Instant::now(); }\n', /sim\/\* reads no wall clock/],
    ['use std::collections::HashMap;\n', /sim\/\* uses no HashMap\/HashSet/],
    ['async fn f() { g().await; }\n', /sim\/\* has no async/],
    ['fn f() { tokio::spawn(async {}); }\n', /sim\/\* has no async/],
  ]) {
    const r = src(math, text);
    rejects(r, new RegExp(`crates/sim/math/src/lib\\.rs:\\d+\\s+.*\\(rule: ${rule.source}`));
  }
  // A comment is not code.
  passes(src(math, '// use std::collections::HashMap;\n'));
  passes(src(rng, 'struct S { x: usize }\nfn f() { let a = 1.0_f32.mul_add(2.0, 3.0); }\n'));
  rejects(src(world, 'fn f() { let a = 1.0_f32.mul_add(2.0, 3.0); }\n'), /rb_sim_world uses no mul_add/);
  rejects(src(world, 'pub struct S {\n    n: usize,\n}\n'), /no usize\/isize in sim state/);
  rejects(src(contract, 'pub(crate) struct S { n: isize }\n'), /no usize\/isize in sim state/);
  // Outside a struct the types are free.
  passes(src(world, 'fn f(n: usize) -> usize { n }\n'));
});

test('the game crates depend on what their row allows and deny the web stack', () => {
  // ticket takes no workspace crate.
  rejects(
    check(swap(side, ticket, { ...ticket, deps: ['rb_sim_world'] })),
    /rb_game_ticket: depends on rb_sim_world\s+\(rule: game\/ticket may depend on no workspace crate only/,
  );
  rejects(check(swap(side, ticket, { ...ticket, deps: ['rb_game_room'] })), /rb_game_ticket: depends on rb_game_room/);
  // room: sim only, and no tokio / chrono / web stack, dev or not.
  passes(check(swap(side, room, { ...room, dev: ['rb_sim_math'] })));
  rejects(
    check(swap(side, room, { ...room, deps: ['rb_sim_world', 'rb_game_ticket'] })),
    /rb_game_room: depends on rb_game_ticket/,
  );
  rejects(
    check(swap(side, room, { ...room, dev: ['rb_kernel_core'] })),
    /rb_game_room: depends on rb_kernel_core \(dev\)/,
  );
  rejects(
    check(swap(side, room, { ...room, deps: ['tokio'] })),
    /rb_game_room: depends on tokio\s+\(rule: game\/room must not use tokio/,
  );
  rejects(check(swap(side, room, { ...room, deps: ['chrono'] })), /rb_game_room: depends on chrono/);
  // shard: sim and room.
  passes(check(swap(side, shard, { ...shard, dev: ['rb_sim_netcode'] })));
  rejects(check(swap(side, shard, { ...shard, deps: ['rb_game_net'] })), /rb_game_shard: depends on rb_game_net/);
  rejects(check(swap(side, shard, { ...shard, deps: ['serde_json'] })), /rb_game_shard: depends on serde_json/);
  // net: sim; host: everything of its side.
  rejects(check(swap(side, net, { ...net, deps: ['rb_game_room'] })), /rb_game_net: depends on rb_game_room/);
  passes(check(swap(side, host, { ...host, deps: ['rb_game_shard', 'rb_game_net', 'rb_game_ticket'] })));
  rejects(check(swap(side, host, { ...host, deps: ['axum'] })), /rb_game_host: depends on axum/);
  // game/app: the game side plus GAME_SAFE_API, never a module.
  passes(check(swap(side, gameApp, { ...gameApp, deps: ['rb_game_ticket', 'rb_infra_queue', 'rb_infra_storage'] })));
  rejects(check(swap(side, gameApp, { ...gameApp, deps: ['rb_mod_users'] })), /rb_game_app: depends on rb_mod_users/);
  rejects(check(swap(side, gameApp, { ...gameApp, deps: ['sqlx'] })), /rb_game_app: depends on sqlx/);
});

test('the game bins take their own targets', () => {
  passes(check(swap(side, wasm, { ...wasm, deps: ['rb_sim_contract'] })));
  rejects(check(swap(side, wasm, { ...wasm, deps: ['rb_game_room'] })), /rb_bin_wasm: depends on rb_game_room/);
  rejects(check(swap(side, wasm, { ...wasm, deps: ['tokio'] })), /rb_bin_wasm: depends on tokio/);
  rejects(check(swap(side, wasm, { ...wasm, deps: ['serde_json'] })), /rb_bin_wasm: depends on serde_json/);
  rejects(check(swap(side, loadbot, { ...loadbot, deps: ['sqlx'] })), /rb_bin_loadbot: depends on sqlx/);
  rejects(
    check(swap(side, contractGen, { ...contractGen, deps: ['rb_kernel_core'] })),
    /rb_bin_contract_gen: depends on rb_kernel_core/,
  );
  passes(check(swap(side, gameBin, { ...gameBin, deps: ['rb_game_shard', 'rb_sim_netcode'] })));
  rejects(check(swap(side, gameBin, { ...gameBin, deps: ['rb_mod_users'] })), /rb_bin_game: depends on rb_mod_users/);
});

test('ticket and room read no clock; net and host start no thread', () => {
  const src = (c, text) => check(swap(side, c, { ...c, src: { 'lib.rs': text } }));
  for (const c of [ticket, room]) {
    rejects(src(c, 'fn f() { let t = std::time::Instant::now(); }\n'), /\(rule: time is passed in, never read here/);
    rejects(
      src(c, 'fn f() { std::thread::sleep(std::time::Duration::from_secs(1)); }\n'),
      /\(rule: this game crate starts no thread/,
    );
  }
  for (const c of [net, host]) {
    rejects(
      src(c, 'fn f() { std::thread::spawn(|| {}); }\n'),
      /\(rule: game\/net and game\/host run on tokio, no std::thread/,
    );
    // The other rules do not reach them.
    passes(
      src(c, 'fn f() { let t = std::time::Instant::now(); std::thread::sleep(std::time::Duration::from_secs(1)); }\n'),
    );
  }
});

test('an API crate never uses sim/* or game/*, but matchmaking uses rb_game_ticket', () => {
  rejects(
    check(swap(side, users, { ...users, deps: ['rb_kernel_core', 'rb_sim_math'] })),
    /rb_mod_users: depends on rb_sim_math\s+\(rule: the API never uses sim\/\* or game\/\*/,
  );
  rejects(check(swap(side, app, { ...app, deps: ['rb_game_room'] })), /rb_app: depends on rb_game_room/);
  const matchmaking = {
    path: 'modules/matchmaking',
    name: 'rb_mod_matchmaking',
    deps: ['rb_kernel_core', 'rb_game_ticket'],
  };
  passes(check([...side, matchmaking]));
  rejects(
    check([...side, { ...matchmaking, deps: ['rb_kernel_core', 'rb_game_room'] }]),
    /rb_mod_matchmaking: depends on rb_game_room/,
  );
});

test('transitive dependencies: the sim allowlist on wasm32, no tokio or web stack behind a game crate', () => {
  const withUuid = check(swap(side, math, { ...math, deps: ['uuid'] }));
  rejects(withUuid, /rb_sim_math: pulls uuid on wasm32 \(cargo tree\)/);
  // A game crate that pulls tokio through a sim crate is refused, even though its own edge is fine.
  const leak = check([
    ...swap(side, room, { ...room, deps: ['rb_sim_leak'] }),
    { path: 'sim/leak', name: 'rb_sim_leak', deps: ['tokio'] },
  ]);
  rejects(leak, /rb_game_room: pulls tokio \(cargo tree\)\s+\(rule: game\/room has no tokio, even transitively/);
  // The web stack is refused the same way: here behind a reused infra crate, which may name it.
  const web = check(swap(side, infraCache, { ...infraCache, deps: ['rb_kernel_core', 'axum'] }));
  rejects(web, /rb_game_app: pulls axum \(cargo tree\)/);
  assert.match(web.out, /rb_bin_game: pulls axum \(cargo tree\)/);
});
