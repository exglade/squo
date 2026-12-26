// Use the parser and writer from the pinned Release Please package without
// creating a release PR or giving the generator a GitHub write token.
const { execFileSync } = require('node:child_process');
const { writeFileSync } = require('node:fs');
const { parseConventionalCommits } = require('release-please/build/src/commit');
const { DefaultChangelogNotes } = require('release-please/build/src/changelog-notes/default');

// Release Please already marks breaking changes with a warning symbol.
const icons = new Map([
  ['Features', '✨'],
  ['Bug Fixes', '🐛'],
  ['Performance Improvements', '⚡'],
  ['Reverts', '↩️'],
]);

function git(...args) {
  return execFileSync('git', args, { encoding: 'utf8' });
}

async function main() {
  const [currentTag, output] = process.argv.slice(2);
  const [owner, repository] = process.env.GITHUB_REPOSITORY.split('/');
  const versionTag = /^v\d+\.\d+\.\d+$/;
  if (!versionTag.test(currentTag)) throw new Error('Expected a vMAJOR.MINOR.PATCH tag');
  const previousTag = git('tag', '--merged', 'HEAD', '--sort=-version:refname')
    .split('\n').find(tag => versionTag.test(tag) && tag !== currentTag);
  const range = previousTag ? `${previousTag}..HEAD` : 'HEAD';
  const fields = git('log', '-z', '--format=%H%x00%B', range).split('\0');
  const commits = [];
  for (let i = 0; i + 1 < fields.length; i += 2) {
    const sha = fields[i];
    // The initial import predates Conventional Commits. Give it a release
    // summary without changing the published commit or its link.
    const message = sha === '30fa14792f341503cac8f41140889aad502b65b6'
      ? 'feat: optimize and convert images in files or folders while preserving the originals'
      : fields[i + 1].trim();
    commits.push({ sha, message });
  }

  const notes = await new DefaultChangelogNotes({ headerPartial: ' ' }).buildNotes(
    parseConventionalCommits(commits),
    { owner, repository, currentTag, previousTag, version: currentTag.slice(1), targetBranch: 'main' }
  );
  const sections = [
    '### 📦 Windows x64',
    'Extract the Windows x64 ZIP. Keep `squo.exe` and `squo-worker.exe` together and run `.\\squo.exe --help` in PowerShell.',
    notes.replace(/^### (.+)$/gm, (heading, title) =>
      icons.has(title) ? `### ${icons.get(title)} ${title}` : heading),
  ];
  writeFileSync(output, sections.filter(Boolean).join('\n\n') + '\n');
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
