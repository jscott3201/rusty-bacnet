import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { parseDocument } from 'yaml';

const source = readFileSync(new URL('../../../.github/workflows/docs-pages.yml', import.meta.url), 'utf8');
const document = parseDocument(source, { uniqueKeys: true });
assert.deepEqual(document.errors, [], 'workflow must be valid YAML without duplicate keys');
const workflow = document.toJS();
const { build, browser, validate, deploy } = workflow.jobs;
const step = (id, job = build) => {
  const matches = job.steps.filter((entry) => entry.id === id);
  assert.equal(matches.length, 1, `exactly one ${id} step`);
  return matches[0];
};
// Compare GitHub expressions as contract text, not a home-grown interpreter.
const publishCondition = "github.event_name == 'workflow_dispatch' && inputs.publish == true && github.ref == 'refs/heads/dev' && github.repository == 'jscott3201/rusty-bacnet'";
const expression = (condition) => `\${{ ${condition} }}`;

test('docs run automatically only for relevant pull requests, and publish defaults off', () => {
  assert.deepEqual(Object.keys(workflow.on).sort(), ['pull_request', 'workflow_dispatch']);
  assert.deepEqual(workflow.on.pull_request, {
    branches: ['dev', 'main'],
    paths: [
      'website/**', '.github/workflows/docs-pages.yml', 'firmware/link/*-budget.toml',
      'crates/rusty-bacnet/rusty_bacnet.pyi', 'Cargo.toml', 'crates/*/Cargo.toml',
    ],
  });
  // The website/** filter covers this guard as well as the lockfile and site.
  assert.deepEqual(workflow.on.workflow_dispatch.inputs, {
    publish: {
      description: 'Publish the reviewed site from dev',
      type: 'boolean', default: false, required: true,
    },
    expected_sha: {
      description: 'Full reviewed dev commit SHA (required when publish is true)',
      type: 'string', default: '', required: false,
    },
  });
});

test('only the separate deployment job has Pages and OIDC permissions', () => {
  assert.equal(workflow.permissions, undefined, 'no global permissions');
  assert.deepEqual(Object.keys(workflow.jobs), ['build', 'browser', 'validate', 'deploy']);
  assert.deepEqual(build.permissions, { contents: 'read' });
  assert.deepEqual(browser.permissions, { contents: 'read' });
  assert.deepEqual(validate.permissions, {});
  assert.deepEqual(deploy.permissions, { pages: 'write', 'id-token': 'write' });
  for (const job of [build, browser, validate]) assert.equal(job.environment, undefined);
  assert.deepEqual(deploy.environment, {
    name: 'github-pages', url: expression('steps.deployment.outputs.page_url'),
  });
});

test('validation uses the event SHA without persisted checkout credentials or ref inputs', () => {
  assert.deepEqual(step('checkout').with, {
    ref: expression('github.sha'), 'persist-credentials': false, 'fetch-depth': 2,
  });
  assert.deepEqual(step('checkout', browser).with, {
    ref: expression('github.sha'), 'persist-credentials': false,
  });
  for (const job of [build, browser]) assert.equal(step('checkout', job).if, undefined);
  assert.equal(step('publication-request').if,
    expression("github.event_name == 'workflow_dispatch' && inputs.publish == true"));
  assert.deepEqual(step('publication-request').env, { EXPECTED_SHA: expression('inputs.expected_sha') });
});

test('native Ubuntu jobs install the lockfile and Chromium and run the complete verify script between them', () => {
  assert.equal(build.name, 'Build and unit tests');
  assert.equal(browser.name, 'Browser tests (${{ matrix.shard }} of 4)');
  assert.equal(build['timeout-minutes'], 15);
  assert.equal(browser['timeout-minutes'], 25);
  assert.equal(build.if, undefined);
  assert.equal(build.env, undefined);
  assert.equal(build.strategy, undefined);
  assert.deepEqual(browser.env, { DOCS_TEST_PORT: '46329' });
  for (const job of [build, browser]) {
    assert.equal(job['runs-on'], 'ubuntu-latest');
    assert.equal(job.container, undefined);
    assert.deepEqual(job.defaults, { run: { 'working-directory': 'website', shell: 'bash' } });
    assert.deepEqual(step('node', job).with, {
      'node-version': '24', cache: 'npm', 'cache-dependency-path': 'website/package-lock.json',
    });
  }
  assert.deepEqual(build.steps.map((entry) => entry.id), [
    'checkout', 'publication-request', 'release-tag', 'node', 'dependencies', 'verify', 'scope', 'site', 'pages', 'provenance',
  ]);
  assert.deepEqual(browser.steps.map((entry) => entry.id), [
    'checkout', 'node', 'dependencies', 'browser', 'site', 'test', 'reports',
  ]);
  for (const [id, job, command] of [
    ['dependencies', build, 'npm ci'],
    ['verify', build, 'npm run verify:site'],
    ['dependencies', browser, 'npm ci'],
    ['browser', browser, 'npx playwright install --with-deps chromium'],
  ]) {
    assert.equal(step(id, job).run, command);
    assert.equal(step(id, job).if, undefined, `${id} must not skip validation`);
    assert.equal(step(id, job).env, undefined, `${id} must not override the test configuration`);
  }
  const scripts = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8')).scripts;
  assert.equal(scripts.verify, 'npm run verify:site && npm run test:e2e', 'the two jobs run what verify runs');
  for (const job of Object.values(workflow.jobs)) {
    assert.equal(job['continue-on-error'], undefined);
    for (const entry of job.steps) assert.equal(entry['continue-on-error'], undefined);
  }
  assert.deepEqual(build.steps.filter((entry) => entry.run).map((entry) => entry.id),
    ['publication-request', 'release-tag', 'dependencies', 'verify', 'scope', 'provenance']);
});

test('the browser jobs share every test of the one built site between them', () => {
  assert.equal(browser.needs, 'build');
  assert.equal(browser.if, expression("needs.build.outputs.browser == 'true'"));
  const { shard } = browser.strategy.matrix;
  assert.deepEqual(shard, shard.map((_, index) => index + 1), 'shards count from 1 with none left out');
  assert.equal(browser.strategy['fail-fast'], false);
  assert.ok(browser.name.endsWith(`of ${shard.length})`));
  assert.equal(step('test', browser).run, `npm run test:e2e -- --shard="$SHARD/${shard.length}"`);
  assert.deepEqual(step('test', browser).env, { SHARD: expression('matrix.shard') });
  assert.equal(step('test', browser).if, undefined);
  assert.equal(step('site').with.path, 'website/dist');
  assert.equal(step('site').with['if-no-files-found'], 'error');
  assert.equal(step('site').if, expression("steps.scope.outputs.browser == 'true'"));
  assert.deepEqual(step('site', browser).with, { name: step('site').with.name, path: 'website/dist' });
});

// Run the real step with `git` stubbed: diff answers 0 (no website change),
// 1 (a change) or 128 (an error, such as a missing parent).
const scope = (eventName, diffStatus) => {
  const result = spawnSync('bash', ['--noprofile', '--norc', '-e', '-o', 'pipefail', '-c',
    `git() { [ "$*" = 'diff --quiet HEAD^1 HEAD -- . ../.github/workflows/docs-pages.yml' ] || exit 9; return ${diffStatus}; }\n${step('scope').run}`], {
    env: { PATH: process.env.PATH, EVENT_NAME: eventName, GITHUB_OUTPUT: '/dev/null' }, encoding: 'utf8', timeout: 5_000,
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
};

test('only a pull request that leaves the website and this workflow alone skips the browser tests', () => {
  assert.deepEqual(build.outputs, { browser: expression('steps.scope.outputs.browser') });
  assert.equal(step('scope').if, undefined);
  assert.deepEqual(step('scope').env, { EVENT_NAME: expression('github.event_name') });
  assert.equal(scope('pull_request', 0), 'browser=false');
  assert.equal(scope('pull_request', 1), 'browser=true');
  assert.equal(scope('pull_request', 128), 'browser=true');
  assert.equal(scope('workflow_dispatch', 0), 'browser=true');
});

test('Docs validation always reports, and passes only when the build and the browser tests it needs did', () => {
  assert.equal(validate.name, 'Docs validation');
  assert.equal(validate.if, expression('always()'));
  assert.deepEqual(validate.needs, ['build', 'browser']);
  assert.equal(validate.steps.length, 1);
  const result = step('result', validate);
  assert.deepEqual(result.env, {
    BUILD: expression('needs.build.result'),
    NEEDED: expression('needs.build.outputs.browser'),
    BROWSER: expression('needs.browser.result'),
  });
  const passes = (BUILD, NEEDED, BROWSER) => spawnSync('bash', ['--noprofile', '--norc', '-e', '-c', result.run], {
    env: { PATH: process.env.PATH, BUILD, NEEDED, BROWSER }, encoding: 'utf8', timeout: 5_000,
  }).status === 0;
  assert.ok(passes('success', 'true', 'success'));
  assert.ok(passes('success', 'false', 'skipped'));
  for (const [buildResult, needed, browserResult] of [
    ['success', 'true', 'skipped'], ['success', 'true', 'failure'], ['success', 'true', 'cancelled'],
    ['success', 'false', 'failure'], ['success', '', 'skipped'],
    ['failure', '', 'skipped'], ['failure', 'true', 'success'], ['cancelled', '', 'skipped'],
  ]) assert.ok(!passes(buildResult, needed, browserResult), `${buildResult}, ${needed}, ${browserResult}`);
});

// The sample notes link the release's tag (#2648); the test that checks the
// linked paths needs the tag, which the shallow checkout lacks.
// Run the real step with `git` stubbed (ls-remote's output goes to /dev/null):
// ls-remote answers as the remote
// would (0 the tag exists, 2 it doesn't, 128 the remote failed) and fetch
// succeeds or fails.
const fetchTag = (lsRemote, fetchStatus) => spawnSync('bash', ['--noprofile', '--norc', '-e', '-o', 'pipefail', '-c',
  `git() { echo "git $*"; case "$1" in ls-remote) return ${lsRemote} ;; fetch) return ${fetchStatus} ;; esac; }\n${step('release-tag').run}`], {
  cwd: new URL('../../', import.meta.url), encoding: 'utf8', timeout: 5_000,
});

test('validation fetches the site release\'s tag, fails when it exists but the fetch fails, and passes only a missing tag', () => {
  const fetch = step('release-tag');
  assert.equal(fetch.if, undefined);
  assert.equal(fetch.env, undefined);
  const release = readFileSync(new URL('../../src/lib/site.mjs', import.meta.url), 'utf8').match(/^export const release = '([0-9.]+)';$/m)[1];
  const tag = `refs/tags/v${release}`;
  let result = fetchTag(0, 0);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, `git fetch --no-tags --depth=1 origin ${tag}:${tag}\n`);
  // The release PR: no tag yet, and the sample test knows every sample is pinned.
  result = fetchTag(2, 0);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, `No tag v${release} yet.\n`);
  for (const [lsRemote, fetchStatus] of [[0, 1], [128, 0]]) {
    assert.notEqual(fetchTag(lsRemote, fetchStatus).status, 0, `ls-remote ${lsRemote}, fetch ${fetchStatus}`);
  }
});

test('only a successful manual canonical dev publication uploads dist and deploys the same named artifact', () => {
  assert.equal(step('pages').if, expression(publishCondition));
  assert.deepEqual(step('pages').with, {
    name: 'github-pages', path: 'website/dist', 'retention-days': 1, 'include-hidden-files': false,
  });
  assert.equal(deploy.needs, 'validate');
  assert.equal(deploy.if, expression(`needs.validate.result == 'success' && ${publishCondition}`));
  assert.equal(deploy['runs-on'], 'ubuntu-latest');
  assert.equal(deploy['timeout-minutes'], 15);
  assert.equal(deploy.steps.length, 1, 'no checkout, fetch, rebuild or other artifact source in deploy');
  assert.equal(deploy.steps[0].id, 'deployment');
  assert.deepEqual(deploy.steps[0].with, { artifact_name: step('pages').with.name });
  assert.equal(deploy.steps[0].run, undefined);
  assert.equal(deploy.steps[0].if, undefined);
});

test('browser failure artifacts are bounded and separate from the public Pages artifact', () => {
  assert.equal(step('reports', browser).if, expression('failure()'));
  assert.deepEqual(step('reports', browser).with, {
    name: 'docs-browser-failure-${{ matrix.shard }}-${{ github.run_id }}-${{ github.run_attempt }}',
    path: 'website/playwright-report\nwebsite/test-results\n',
    'retention-days': 7, 'if-no-files-found': 'ignore', 'include-hidden-files': false,
  });
  assert.equal(new Set([step('reports', browser), step('site'), step('pages')].map((entry) => entry.with.name)).size, 3);
  assert.deepEqual(step('provenance').env, { PAGES_ARTIFACT_ID: expression('steps.pages.outputs.artifact_id') });
  assert.match(step('provenance').run, /"\$GITHUB_SHA" "\$PAGES_ARTIFACT_ID" >> "\$GITHUB_STEP_SUMMARY"/);
});

test('PR cancellation is isolated from the serialized manual publication lane', () => {
  assert.deepEqual(workflow.concurrency, {
    group: "docs-pages-${{ github.event_name == 'workflow_dispatch' && inputs.publish == true && 'publish' || format('{0}-{1}', github.event_name, github.ref) }}",
    'cancel-in-progress': expression("github.event_name == 'pull_request'"),
  });
  for (const job of Object.values(workflow.jobs)) assert.equal(job.concurrency, undefined);
});

test('every external action is pinned to the reviewed immutable release', () => {
  const pins = [
    ['actions/checkout', '3d3c42e5aac5ba805825da76410c181273ba90b1', 'v7'],
    ['actions/setup-node', '249970729cb0ef3589644e2896645e5dc5ba9c38', 'v6'],
    ['actions/upload-artifact', '043fb46d1a93c77aae656e7c1c64a875d1fc6a0a', 'v7.0.1'],
    ['actions/download-artifact', '3e5f45b2cfb9172054b4087a40e8e0b5a5461e7c', 'v8.0.1'],
    ['actions/upload-pages-artifact', 'fc324d3547104276b827a68afc52ff2a11cc49c9', 'v5'],
    ['actions/deploy-pages', '368f82528645a54fb793d4d04e342629a3f51346', 'v5'],
  ];
  const actions = Object.values(workflow.jobs).flatMap((job) => job.steps)
    .filter((entry) => entry.uses).map((entry) => entry.uses);
  assert.deepEqual([...new Set(actions)].sort(), pins.map(([action, sha]) => `${action}@${sha}`).sort());
  for (const [action, sha, version] of pins) {
    assert.match(sha, /^[0-9a-f]{40}$/);
    assert.ok(source.includes(`uses: ${action}@${sha} # ${version}\n`));
  }
});

// Execute the real, side-effect-free Bash guard with environment fixtures.
// This tests the expected-SHA check, not GitHub's event/expression engine.
const reviewedSha = 'b455b8677be88966cb5d1452cd4cc587266468bd';
const publicationEnv = {
  GITHUB_REPOSITORY: 'jscott3201/rusty-bacnet', GITHUB_REF: 'refs/heads/dev',
  GITHUB_SHA: reviewedSha, EXPECTED_SHA: reviewedSha,
};
for (const [label, overrides, accepted] of [
  ['exact reviewed dev commit', {}, true],
  ['missing expected SHA', { EXPECTED_SHA: '' }, false],
  ['abbreviated SHA', { EXPECTED_SHA: reviewedSha.slice(0, 7) }, false],
  ['branch moved before dispatch', { GITHUB_SHA: '0'.repeat(40) }, false],
  ['other branch', { GITHUB_REF: 'refs/heads/main' }, false],
  ['tag named dev', { GITHUB_REF: 'refs/tags/dev' }, false],
  ['fork repository', { GITHUB_REPOSITORY: 'fork/rusty-bacnet' }, false],
  ['shell-shaped input', { EXPECTED_SHA: '$(exit 0)' }, false],
]) {
  test(`publication request guard: ${label}`, () => {
    const result = spawnSync('bash', ['--noprofile', '--norc', '-e', '-o', 'pipefail', '-c', step('publication-request').run], {
      env: { ...publicationEnv, ...overrides }, encoding: 'utf8', timeout: 5_000,
    });
    assert.equal(result.error, undefined);
    assert.equal(result.signal, null);
    assert.equal(result.status, accepted ? 0 : 1, result.stderr);
  });
}
