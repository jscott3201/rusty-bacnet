// The one rule for post-release text. A release-scoped page describes the
// release and keeps no "On `dev` after the release" heading; a statement on
// it that holds only on `dev` sits in a callout with that title, the same
// callout the dev-tracking pages (the references, the capability tables)
// open with. Every link into the repository at the dev branch sits inside
// such a callout.
import assert from 'node:assert/strict';

export const repo = 'https://github.com/jscott3201/rusty-bacnet';
export const devHeading = '\n## On `dev` after the release\n';
export const devNote = ':::note[On `dev` after the release]';
/** Any link into the repository at the dev branch: blob/, tree/, raw/, commits/ and so on. */
export const devRef = new RegExp(`${repo.replaceAll('.', '\\.')}/[a-z]+/dev/`);
const devNotes = /^:::note\[On `dev` after the release\]\n([\s\S]*?)^:::$/gm;

/**
 * Split a plain-text page body into its release-scoped text and the text of
 * its dev callouts (empty when it has none), and check that the page keeps no
 * dev heading and that the release-scoped text has no dev link.
 */
export function splitDevSection(body, label) {
  assert.ok(!body.includes(devHeading), `${label}: no dev heading; use the dev callout`);
  const notes = [];
  const released = body.replace(devNotes, (_, text) => {
    notes.push(text);
    return '';
  });
  assert.doesNotMatch(released, devRef, `${label}: dev links only in a dev callout`);
  return { released, onDev: notes.join('\n') };
}
