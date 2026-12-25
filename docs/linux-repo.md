# The apt and dnf repositories

With them, Debian, Ubuntu and Fedora update Shard with the rest of the system. **They are built and tested, but off**: nothing is published until the author does [Turn them on](#turn-them-on).

| What | Where |
|---|---|
| Fetch the packages of the last five stable releases and check their minisign signature | `tools/release/linux-repo-fetch.sh` |
| Build both repositories and sign them | `tools/release/linux-repo.sh` |
| Check a built one, or a copy of the published one, with only the public key | `tools/release/linux-repo-check.sh` |
| The file that people add to their system, for apt and for dnf | `tools/release/linux-repo-source.sh` |
| Test it on clean systems, at its real address, before it is published | `tools/release/smoke-linux-repo.sh` |
| Do all of it when a stable release is published | `.github/workflows/linux-repo.yml` |
| Public key (it doesn't exist yet) | `tools/release/linux-repo.asc` |

`linux-repo.yml` starts after a release is published, and nothing waits for it. If it fails, the release stays as it is, and people keep the repository they had. Each run builds the whole site from the releases, so starting a new one by hand is the way to repair it, and to drop a version that was withdrawn (turn its release back into a draft first). The same packages, key and `SOURCE_DATE_EPOCH` give the same bytes.

Only stable versions go in. A beta channel would be one more folder, but betas come out several times a week and each one takes 58 MB of the 1 GB. Whoever wants them has them in the releases, and the app's beta channel tells them.

## Where it is hosted

**GitHub Pages, deployed from Actions, at our own address `packages.shardlauncher.com`.**

| | GitHub Pages | Files of a release | Vercel (Hobby) |
|---|---|---|---|
| Cost | 0 | 0 | 0, only for non-commercial use* |
| Size | [1 GB](https://docs.github.com/en/pages/getting-started-with-github-pages/github-pages-limits): 17 versions at 58 MB each. We keep five | [2 GiB per file, no limit in total](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases#storage-and-bandwidth-quotas) | [100 MB per upload from the CLI*](https://vercel.com/docs/limits) |
| Traffic | [100 GB a month, soft](https://docs.github.com/en/pages/getting-started-with-github-pages/github-pages-limits): about 3,400 downloads. Over it, GitHub may write or stop serving the site; it doesn't charge | No limit | [100 GB a month*](https://vercel.com/docs/limits/fair-use-guidelines); over it, the project can be paused |
| Upkeep | None: same account, no more secrets than the signing key | A release that is not a version, among the real ones. Files can't have folders, which dnf needs, and are [deleted and uploaded one by one](https://docs.github.com/en/rest/releases/assets#upload-a-release-asset), so for a moment the repository is broken. [Immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) would end it | Another account and another secret |

\* Read in search results on 2026-12-25; vercel.com could not be opened.

If the traffic gets close to the limit, the way out is a host that redirects, such as Cloudflare Workers: the index there and the packages in their releases. That is why the address is our own. It stays written on each computer, and moving the site is then a change of DNS that nobody notices.

## How it is signed

One key only for this, separate from the minisign one: RSA 4096, without subkeys and **without an expiry date**. An expired key blocks the updates of everybody who has it until they do something by hand, and a subkey protects little here, because apt and dnf only learn about a change when they get a new key file.

- **apt** checks `InRelease`, which has the hash of the index, which has the hash of each `.deb`. The key is inside `shard-launcher.sources` (`Signed-By`), so it is only good for this repository.
- **dnf** checks the signature inside each `.rpm`, with a key that is on the computer and not at our address. The `.rpm` of the repository is the one of the release plus that signature. `repomd.xml` is signed too, but `repo_gpgcheck` is off, as in Fedora's own repositories: dnf5 asks about that key apart, and what updates without asking would skip us. Without it, someone who controlled the address could hide a new version, not deliver a false package. Whoever wants the check sets `repo_gpgcheck=1`.
- There is no `Valid-Until`: the repository is only built on releases, and it would expire in between.

### Create the key

On your own computer, with GnuPG 2.2 or newer, in the folder of the repository:

```sh
export GNUPGHOME="$HOME/shard-linux-repo-key"
mkdir -m 700 "$GNUPGHOME"
gpg --batch --passphrase '' --quick-generate-key 'Shard Launcher packages <sebaspi0922@users.noreply.github.com>' rsa4096 sign never
gpg --armor --export-secret-keys > "$GNUPGHOME/private.asc"
gpg --armor --export > tools/release/linux-repo.asc
gpg --fingerprint
```

- `tools/release/linux-repo.asc` is public: commit it. Don't export it again later, so that its bytes don't change.
- `private.asc` and the file in `openpgp-revocs.d/` (the revocation certificate) are secret. They never go in the repository, in a chat or in a ticket.

Keep them in the same two places as the copy of the minisign key: the password manager and a drive that is not plugged in. GitHub gets the private key as a secret of an environment, and can't show it again. Then delete the folder:

```sh
gh secret set LINUX_REPO_KEY --env linux-repo --repo sebaspi0922/shard-launcher < "$GNUPGHOME/private.asc"
gpgconf --kill all && rm -r "$GNUPGHOME"
unset GNUPGHOME
```

The environment has to exist before: it is step 2 of [Turn them on](#turn-them-on).

### Change it calmly

It never expires, so there is no renewal. To change it, for example for another algorithm:

1. Make the new one apart, and put its public part after the old one:

   ```sh
   export GNUPGHOME="$HOME/shard-linux-repo-key-2"
   mkdir -m 700 "$GNUPGHOME"
   gpg --batch --passphrase '' --quick-generate-key 'Shard Launcher packages <sebaspi0922@users.noreply.github.com>' rsa4096 sign never
   gpg --armor --export-secret-keys > "$GNUPGHOME/private.asc"
   gpg --armor --export >> tools/release/linux-repo.asc
   ```

   Mind the `>>`. Save `private.asc` and the revocation certificate with the others, but **don't touch the secret yet**.
2. Publish at least a couple of versions like that, with [the packages setting up the repository](#should-the-packages-set-it-up): each update brings both keys. Announce the change and the fingerprint of the new key.
3. Put the new private key in the secret. `linux-repo.sh` signs with whichever of the two it has.
4. After some months, delete the first block of the file, which is the old key.

apt changes without a word. dnf asks once whether to trust the new key. Whoever added the repository by hand and never had a package that brings it is in the same place as if the key had been lost.

### If it is lost

If a copy is left, put it back in the secret. If not, nobody is in danger and the installed Shard keeps working, but every computer that has the old key needs the new one put by hand. **On Fedora it is worse than losing the updates of Shard: `dnf upgrade` stops, with the rest of the system, as soon as it finds a version signed with a key it doesn't have.** So, in this order:

1. Set `LINUX_REPO` to `off`. What is published stays, and works.
2. [Create another key](#create-the-key), with its secret, and commit the new file.
3. Tell people before anything is signed with it, in the release notes and on the website, that they will have to repeat the commands of the guide that add the repository, and from what day: until step 5 the site still gives the old key. On Fedora, whoever finds the upgrade stopped can go on with `sudo dnf upgrade --exclude=shard-launcher`.
4. If the packages set up the repository, the ones already published carry the old key and would put it back. Publish a new version, and turn the older releases into drafts (or delete their `.deb` and `.rpm`), so they don't get into the repository again.
5. Turn it on again, run the workflow (`gh workflow run linux-repo.yml --ref main`) and tell people that they can repeat the commands now.

### If it leaks

A false package also needs our address: the key alone doesn't get anything into a computer. Even so, act the same day:

1. Set `LINUX_REPO` to `off` and delete the secret.
2. Look at who could change the site: the account, its tokens, the DNS and the last runs of `linux-repo.yml`. `linux-repo-check.sh` doesn't say if what is published is ours, because whoever has the key passes it. Compare each package with the one in its release, which is signed with another key. The `.deb` has to be the same file. The `.rpm` only differs in the signature, so `rpm -qp --nosignature --qf '%{SHA256HEADER}\n' <file>` has to give the same for both.
3. Do steps 2 to 5 of the section above.
4. Ask people on Fedora to take the old key out too, because rpm keeps its own copy: `sudo rpmkeys --delete <fingerprint>`, without spaces. It comes out like that with `gpg --show-keys --with-colons <old file> | awk -F: '$1 == "fpr" { print $10; exit }'`.
5. Publish the revocation certificate, although apt and dnf don't look for it on their own.

## Should the packages set it up?

Chrome, VS Code and others do: installing the downloaded `.deb` also adds their repository. Ours can. It is off, and it is the author's decision.

| In favor | Against |
|---|---|
| Whoever downloads the package gets updates without doing anything else | The computer trusts our key from then on, with root permissions, and nobody asked. In 2021 Raspberry Pi OS was widely criticized for adding Microsoft's without saying it |
| The key arrives with the package, and so does [the next one](#change-it-calmly) | If the address stops working, `apt update` complains on every one of those computers |
| Otherwise, most people will stay with the notice of the app and the download by hand | `lintian` marks it as an error (`package-installs-apt-sources`): it is meant for packages of Debian itself |

If it is turned on, say so in the guide and the release notes. The recommendation is to turn it on once the repository has worked for a couple of versions.

How it is done: Chrome and VS Code write the file with scripts, which have piled up special cases. Ours is a plain configuration file, without scripts:

- **apt.** Turning it off (`Enabled: no`) or deleting it is respected by the updates. `apt remove` leaves it and `apt purge` takes it away.
- **dnf.** Removing the package takes it away. Turning it off is respected; a deleted one comes back with the next version, so turn it off with `enabled=0`. Going back to a version that didn't bring it takes it away too, also if the person had added it by hand: rpm removes what the package no longer has.
- The file is the same, byte by byte, as the one people add by hand, so neither apt nor dnf asks anything if it was already there. Changing its text makes dpkg ask everybody who touched theirs: change it only for the key or the address.

## Turn them on

The steps are for the author, in this order. Nothing before step 5 is seen by anybody.

1. **The packages.** Publish a stable version that has the `.deb` and the `.rpm`.
2. **The environment of the key.** In **Settings → Environments**, create `linux-repo`. In **Deployment branches and tags**, choose **Selected branches and tags** and add the branch `main` and the tag `v*`.
3. **The key.** [Create it](#create-the-key), commit `tools/release/linux-repo.asc` to `main` and save the secret.
4. **The address.**
   - In your account, **Settings → Pages**, verify `shardlauncher.com`, so that nobody can take the address if the site is off.
   - In the DNS of `shardlauncher.com`, add a `CNAME` record: `packages` → `sebaspi0922.github.io`. In Cloudflare, as **DNS only**.
   - In the repository, **Settings → Pages**, choose **GitHub Actions** as the source and `packages.shardlauncher.com` as the custom domain. When the certificate is ready, check **Enforce HTTPS**.
   - In **Settings → Environments → github-pages**, add the tag `v*` to the allowed ones. By default only `main` is there, and the run of a release would be refused.
5. **The switch.** `gh variable set LINUX_REPO --body on`, and then `gh workflow run linux-repo.yml --ref main`. It builds, tests on the five systems and publishes. Without a stable release that has the packages, or without the key, it stops before publishing.
6. **Try it** on a real computer with the commands that are hidden in [the guide](guide.md).
7. **Tell people.** The texts are written and hidden in comments marked `HOLD: Linux repositories`, in the guide and the two READMEs. Remove the first and the last line of each comment, and change what D8 and [the page about releases](releases.md#the-deb) say.
8. **Later, if you want the packages to set it up:** `gh variable set LINUX_REPO_IN_PACKAGES --body on` before the tag of a version. Think of it as final: a later version without it takes the repository away from everybody on Fedora, and they stop getting updates without a word.

From then on, each stable release updates it. If the run fails, GitHub writes to you: look at the log and start a new one with `gh workflow run linux-repo.yml --ref main`, not with the button that repeats it, which finds two copies of the site or, after a day, none. To turn it off, `gh variable set LINUX_REPO --body off`: what is published stays, without new versions. While a version is out and the repository doesn't have it (it is off, or its run failed or hasn't finished), the notice says that it will come with the system: it only looks at whether the repository is set up. Its button still opens the page with the file.

When a new Debian, Ubuntu LTS or Fedora comes out, change the lists of systems in `linux-repo.yml`, `smoke-linux-repo.sh` and `smoke-package.sh`.
