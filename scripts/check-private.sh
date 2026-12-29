#!/usr/bin/env bash
# Refuses what must never reach this public repository, as far as a pattern can tell (AGENTS.md
# §9), and a few faults a reader of it would meet: broken links, citations of sections that don't
# exist and a CHANGELOG.md out of shape. `make check` and CI run it over every tracked file.
#
#   scripts/check-private.sh                     check the tracked files
#   scripts/check-private.sh --secrets           also scan them with gitleaks, which must be installed
#   scripts/check-private.sh message <file>      check a commit message against the same patterns
#   scripts/check-private.sh --text <file>|-      check any text before it is published: a pull
#                                                request, an issue, release notes
#   scripts/check-private.sh --history <base> [<head>]
#                                                check every commit in <base>..<head>, HEAD by
#                                                default: each added line, file name and size, and
#                                                its message, author and committer. What one commit
#                                                adds and the next removes is public all the same.
#   scripts/check-private.sh --commits           the same for the commits standard input lists
#
# It can't know a name is private. The clone's own list can: info/private-words in the git folder,
# one Perl pattern to a line, blank lines and lines starting with # aside, matched in any case. Git
# never tracks that file, and a match is reported by the list's line number and never by its text,
# so neither a log nor an agent's report repeats the word. The list is matched against each line and,
# in a message, a text and a commit, against a line joined with the next, since a wrap can fall inside
# a name. A file with a NUL byte is read for its strings of printable characters, an image's text and
# EXIF among them. AGENTS.md §9 says what none of this can catch.
set -euo pipefail
export LC_ALL=C

FROM="$PWD"
cd "$(git rev-parse --show-toplevel)"
WORDS="$(git rev-parse --git-common-dir)/info/private-words"

SECRETS=0
MODE=tree
TEXT=""
BASE=""
HEAD=""
case "${1:-}" in
  "") ;;
  --secrets) SECRETS=1 ;;
  message | --text) MODE="${1#--}"
    TEXT="${2:?$1 needs a file}"
    # A path is the caller's, from the folder it runs in.
    case "$TEXT" in - | /*) ;; *) TEXT="$FROM/$TEXT" ;; esac
    [ "$TEXT" = - ] || [ -r "$TEXT" ] || { echo "private: no file $TEXT to read" >&2; exit 1; } ;;
  --commits) MODE=commits ;;
  --history)
    MODE=commits
    BASE="$(git rev-parse --verify --quiet --end-of-options "${2:?--history needs a base}^{commit}")" ||
      { echo "private: no commit $2 to read the history from" >&2; exit 1; }
    HEAD="$(git rev-parse --verify --quiet --end-of-options "${3:-HEAD}^{commit}")" ||
      { echo "private: no commit ${3:-HEAD} to read the history to" >&2; exit 1; } ;;
  *) echo "usage: check-private.sh [--secrets | message <file> | --text <file>|- | --history <base> [<head>] | --commits]" >&2; exit 2 ;;
esac

ok=0
input() {
  case "$MODE" in
    tree) git ls-files -z ;;
    message | text) cat -- "$TEXT" ;;
    commits) if [ -n "$BASE" ]; then git rev-list --reverse "$BASE..$HEAD"; else cat; fi ;;
  esac
}
input | WORDS="$WORDS" MODE="$MODE" perl -CS -e '
  use strict;
  use utf8;
  use warnings;
  # A fixture may name an unpaired surrogate on purpose; matching paths against it is still sound.
  no warnings "surrogate";

  my $bad = 0;
  sub refuse { my ($where, $why) = @_; print STDERR "private: $where: $why\n"; $bad = 1 }

  my @words;
  if (open(my $fh, "<:encoding(UTF-8)", $ENV{WORDS})) {
    while (my $line = <$fh>) {
      chomp $line;
      next if $line =~ /^\s*(?:#|$)/;
      my $word = eval { qr/$line/i };
      if (defined $word) { push @words, [$., $word] } else { refuse("your list of private words", "line $. is no pattern") }
    }
    close $fh;
  }

  # One pattern for all of them, since nearly every line matches none.
  my $any_word = @words ? do { my $all = join "|", map { "(?:$_->[1])" } @words; qr/$all/ } : undef;

  my $address = qr/[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,})/;
  # Reserved example domains, and the no-reply addresses a commit trailer or a clone carries.
  my $made_up_domain = qr/(?:^|\.)(?:example\.(?:com|org|net|invalid|internal)|example|invalid|test|localhost|users\.noreply\.github\.com|noreply\.github\.com|anthropic\.com)$/i;
  # The accounts the tests and the documentation make up.
  my $made_up_home = qr{^(?:Shared|someone|someone-else|example|fixture|testuser|person|fake|other|elsewhere|a|a\.b|o|t|u|you)$};
  my $home = qr{(?<![\w.~-])/(?:Users|home)/([A-Za-z][A-Za-z0-9._-]*)};
  # A git address through a host name of someone`s own SSH configuration, git@<alias>:<path>.
  my $alias = qr{\bgit@(?!github\.com:)(github\.com-[\w.-]+|[\w-]+):[\w.-]+/};
  my $key = qr/-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----/;

  # A name a wrap broke: the list is matched against two lines as one, with a space between and with
  # none, leaving out what marks a comment or a quotation. A line that matches alone was said already.
  sub check_joined {
    my ($where, $line, $next) = @_;
    return unless defined $any_word;
    # A name is short, so the two ends are enough.
    $line = substr($line, -200) if length $line > 200;
    $next = substr($next, 0, 200);
    $line =~ s/\s+$//;
    (my $rest = $next) =~ s{^\s*(?:(?://[/!]?|#+|\*|>|--|\+)\s*)?}{};
    return unless "$line $rest" =~ $any_word || "$line$rest" =~ $any_word;
    for my $entry (@words) {
      next if $line =~ $entry->[1] || $next =~ $entry->[1];
      refuse($where, "with the next line, a word on line $entry->[0] of your list of private words")
        if "$line $rest" =~ $entry->[1] || "$line$rest" =~ $entry->[1];
    }
  }

  # Lines in order, each with the one after it.
  sub check_lines {
    my ($where, @lines) = @_;
    for my $n (1 .. @lines) {
      check_line("$where:$n", $lines[$n - 1]);
      check_joined("$where:$n", @lines[$n - 1, $n]) if $n < @lines;
    }
  }

  # What a file that is no text says all the same. An image keeps its text in chunks of its own, some
  # of them compressed; anything else is read for its runs of printable characters, in one byte or
  # two. A short run is as likely to be noise, so only the chunks are read whole.
  sub check_binary {
    my ($where, $bytes) = @_;
    my @said;
    if ($bytes =~ /^\x89PNG\r\n\x1a\n/) {
      my $at = 8;
      while ($at + 12 <= length $bytes) {
        my ($length, $type) = unpack("N a4", substr($bytes, $at, 8));
        my $data = substr($bytes, $at + 8, $length);
        $at += 12 + $length;
        if ($type eq "tEXt") { push @said, split(/\0/, $data, 2) }
        elsif ($type eq "zTXt" && $data =~ /^([^\0]*)\0\0(.*)$/s) { push @said, $1, inflated($2) }
        elsif ($type eq "iTXt" && $data =~ /^([^\0]*)\0(.)(?:.)([^\0]*)\0([^\0]*)\0(.*)$/s) {
          push @said, $1, $4, $2 eq "\1" ? inflated($5) : $5;
        }
      }
    }
    push @said, $1 while $bytes =~ /([\x20-\x7e]{8,})/g;
    while ($bytes =~ /((?:[\x20-\x7e]\0){8,}|(?:\0[\x20-\x7e]){8,})/g) { (my $wide = $1) =~ tr/\0//d; push @said, $wide }
    my %seen;
    for my $text (@said) {
      utf8::decode($text);
      for my $line (split /\R/, $text) { check_line("$where: its text", $line) unless $seen{$line}++ }
    }
  }

  sub inflated {
    my ($bytes) = @_;
    require Compress::Zlib;
    # Bounded, since a few bytes can stand for gigabytes.
    my ($stream) = Compress::Zlib::inflateInit(-Bufsize => 65536);
    my $text = "";
    while ($stream && length $bytes && length $text < 1024 * 1024) {
      my ($more, $status) = $stream->inflate(my $part = substr($bytes, 0, 4096, ""));
      $text .= $more // "";
      last if $status != Compress::Zlib::Z_OK();
    }
    return $text;
  }

  # What a line of any text may not hold, a commit message included.
  # No refusal repeats what it found: CI prints these lines in a log anyone can read.
  sub check_line {
    my ($where, $line, $fixture) = @_;
    for my $entry (defined $any_word && $line =~ $any_word ? @words : ()) {
      refuse($where, "a word on line $entry->[0] of your list of private words") if $line =~ $entry->[1];
    }
    while (index($line, "/") >= 0 && $line =~ /$home/g) {
      my $name = $1;
      $name =~ s/[.]+$//;
      # `~/home/...` and the like name no account; a made-up account is one of the few above.
      next if $name =~ $made_up_home || $& =~ m{^/home/[A-Z]};
      refuse($where, "the home folder path of a real account; write ~ or /Users/someone");
    }
    return if index($line, "@") < 0 && index($line, "PRIVATE KEY") < 0;
    refuse($where, "a private key") if !$fixture && $line =~ $key;
    refuse($where, "a git address through a host alias; write https://github.com/ or git\@github.com:") if $line =~ $alias;
    while ($line =~ /$address/g) {
      my ($whole, $domain) = ($&, $1);
      next if $whole =~ /^(?:git|noreply)\@github\.com$/ || $domain =~ $made_up_domain || $domain =~ /\.(?:png|svg|jpg)$/i;
      refuse($where, "an email address outside the reserved and no-reply domains; use a reserved domain such as example.com");
    }
  }

  sub read_text {
    my ($file) = @_;
    open(my $fh, "<:raw", $file) or do { refuse($file, "unreadable"); return undef };
    local $/;
    my $bytes = <$fh> // "";
    close $fh;
    # A file with a NUL byte, or one that is invalid UTF-8 on purpose, is no text.
    if (index($bytes, "\0") >= 0 || !utf8::decode($bytes)) { check_binary($file, $bytes); return undef }
    return $bytes;
  }

  if ($ENV{MODE} eq "message" || $ENV{MODE} eq "text") {
    require Encode;
    binmode STDIN, ":raw";
    my $text = Encode::decode("UTF-8", do { local $/; <STDIN> } // "", Encode::FB_DEFAULT());
    if ($ENV{MODE} eq "text") {
      check_lines("text", split /\R/, $text);
      exit $bad;
    }
    my @lines;
    # What follows the scissors line of a verbose commit is the diff, which git drops, as it does a
    # line that starts with #.
    for my $line (split /\n/, $text) {
      last if $line =~ /^# -+ >8 -+$/;
      push @lines, $line =~ /^#/ ? "" : $line;
    }
    check_lines("commit message", @lines);
    exit $bad;
  }

  # What git prints, as text; invalid UTF-8 is replaced, so nothing hides behind it.
  sub git {
    return Encode::decode("UTF-8", git_bytes(@_), Encode::FB_DEFAULT());
  }

  sub git_bytes {
    open(my $fh, "-|:raw", "git", "-c", "core.quotePath=false", "-c", "diff.suppressBlankEmpty=false", @_) or die "git: $!\n";
    local $/;
    my $bytes = <$fh> // "";
    close $fh or die "git $_[0] failed\n";
    return $bytes;
  }

  if ($ENV{MODE} eq "commits") {
    require Encode;
    my $empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    chomp(my @commits = <STDIN>);
    for my $commit (@commits) {
      my $short = "commit " . substr($commit, 0, 10);
      my ($parents, $author, $committer, $message) = split /\0/, git("show", "-s", "--no-show-signature", "--format=%P%x00%an <%ae>%x00%cn <%ce>%x00%B", $commit), 4;
      check_line("$short: author", $author);
      check_line("$short: committer", $committer);
      check_lines("$short: message", split /\n/, $message);

      # A merge is read against its first parent, so what it brings in is read whole.
      my $parent = (split / /, $parents)[0] // $empty;
      my %blobs;
      my @entries = split /\0/, git("diff-tree", "-r", "-z", "--no-renames", "--diff-filter=d", $parent, $commit);
      while (@entries) {
        my ($meta, $file) = splice(@entries, 0, 2);
        my (undef, $mode, undef, $blob) = split / /, $meta;
        check_line("$short: $file", $file);
        next if $mode eq "160000";
        $blobs{$file} = $blob;
        refuse("$short: $file", "larger than 5 MB") if git("cat-file", "-s", $blob) > 5 * 1024 * 1024;
      }

      # --text, or an attribute could hide a file as binary. Hunks are read by their line counts, so
      # no added line passes for a header.
      # The line on each side of an addition comes along, since a name can be broken over the two.
      my ($file, $at, $minus, $plus, %shown) = ("", 0, 0, 0);
      for my $line (split /\n/, git("diff-tree", "-p", "-U1", "--text", "--no-renames", "--no-ext-diff",
          "--no-textconv", "--no-color", "--src-prefix=a/", "--dst-prefix=b/", $parent, $commit)) {
        if ($minus > 0 && $line =~ /^-/) { $minus-- }
        elsif ($plus > 0 && $line =~ /^\+/) { $plus--; push @{ $shown{$file} }, [$at++, substr($line, 1), 1] }
        elsif ($minus > 0 && $plus > 0 && $line =~ /^ /) { $minus--; $plus--; push @{ $shown{$file} }, [$at++, substr($line, 1), 0] }
        elsif ($line =~ /^@@ -[0-9]+(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@/) { ($minus, $at, $plus) = ($1 // 1, $2, $3 // 1) }
        elsif ($line =~ m{^\+\+\+ "?b/(.*?)"?\t?$}) { $file = $1 }
      }
      for my $name (sort keys %shown) {
        my @lines = @{ $shown{$name} };
        # A file with a NUL byte is no text, as in the tree.
        if (grep { index($_->[1], "\0") >= 0 } @lines) {
          if (defined $blobs{$name}) { check_binary("$short: $name", git_bytes("cat-file", "blob", $blobs{$name})) }
          else { refuse("$short: $name", "a name git has to quote, so the file can\x27t be read here") }
          next;
        }
        my $fixture = $name =~ m{(?:^|/)fixtures/};
        for my $n (0 .. $#lines) {
          my ($number, $line, $added) = @{ $lines[$n] };
          check_line("$short: $name:$number", $line, $fixture) if $added;
          next if $n == $#lines || $lines[$n + 1][0] != $number + 1 || !($added || $lines[$n + 1][2]);
          check_joined("$short: $name:$number", $line, $lines[$n + 1][1]);
        }
      }
    }
    exit $bad;
  }

  my @files = do { local $/ = "\0"; map { chomp; $_ } <STDIN> };
  my %present;
  for my $file (@files) {
    my $parent = $file;
    $present{$parent} = 1;
    $present{$parent} = 1 while $parent =~ s{/[^/]+$}{};
  }

  # The numbered headings of the two documents whose sections the rest of the tree cites.
  my %headings;
  for my $doc ("ARCHITECTURE.md", "AGENTS.md") {
    my $text = $present{$doc} ? read_text($doc) : undef;
    if (!defined $text) { refuse($doc, "missing"); next }
    my $fenced = 0;
    for my $line (split /\n/, $text) {
      $fenced = !$fenced if $line =~ /^\s*(?:```|~~~)/;
      next if $fenced;
      $headings{$doc}{$1} = 1 if $line =~ /^#{2,4} ([0-9]+(?:\.[0-9]+)*)\.? /;
    }
  }
  my $run = qr/`?,?\s*(?:§|sections?\s+)((?:§?[0-9]+(?:\.[0-9]+)*(?:\s*(?:[–-]|,|and|or|to)\s*)?)+)/;
  my %citation = map { $_ => qr/\Q$_\E$run/ } keys %headings;

  # A subsection must have its heading, except where the section numbers no subsections and the
  # citation names an item of its list.
  sub check_citation {
    my ($where, $doc, $section) = @_;
    return if $headings{$doc}{$section};
    my $top = (split /\./, $section)[0];
    my $numbered = grep { /^\Q$top\E\./ } keys %{ $headings{$doc} };
    refuse($where, "cites $doc §$section, which $doc has no heading for")
      if $numbered || $section eq $top || !$headings{$doc}{$top};
  }

  sub normalize {
    my @parts;
    for my $part (split m{/}, $_[0]) {
      next if $part eq "" || $part eq ".";
      if ($part eq "..") { return undef unless @parts; pop @parts } else { push @parts, $part }
    }
    return join "/", @parts;
  }

  for my $file (@files) {
    next if -l $file || !-f $file;
    refuse($file, "larger than 5 MB") if -s $file > 5 * 1024 * 1024;
    check_line($file, $file);
    my $text = read_text($file);
    next unless defined $text;
    # A fixture may show what a key looks like, and what a document that breaks a rule does.
    my $fixture = $file =~ m{(?:^|/)fixtures/};
    my $markdown = $file =~ /\.md$/ && !$fixture;
    (my $base = $file) =~ s{/?[^/]+$}{};
    my $changelog = $file eq "CHANGELOG.md";
    my ($n, $fenced, @above) = (0, 0);
    for my $line (split /\n/, $text) {
      $n++;
      my $where = "$file:$n";
      check_line($where, $line, $fixture);
      my $rest = $line;
      for my $doc (keys %headings) {
        next if index($line, $doc) < 0;
        my $cite = $citation{$doc};
        while ($line =~ /$cite/g) { check_citation($where, $doc, $_) for $1 =~ /([0-9]+(?:\.[0-9]+)*)/g }
        $rest =~ s/$cite//g;
      }
      $fenced = !$fenced if $markdown && $line =~ /^\s*(?:```|~~~)/;
      next if !$markdown || $fenced;
      # A cited document`s own bare section signs. A line that names the other one, such as "with
      # their ARCHITECTURE.md sections: gates (§4.2)", cites that one with them.
      if ($headings{$file}) {
        my ($other) = grep { $_ ne $file && index($rest, $_) >= 0 } keys %headings;
        check_citation($where, $other // $file, $_) for $rest =~ /(?<![\w.])§([0-9]+(?:\.[0-9]+)*)/g;
      }
      if ($changelog) {
        # GitHub links a bare #<number>, and the notes are for people who never open an issue.
        refuse($where, "the bare \"$1\"; say what changed instead") if $line =~ /(?<![\w&\/])(#[0-9]+)\b/;
        if ($line =~ /^## /) {
          if ($line =~ /^## ([0-9]+)\.([0-9]+)\.([0-9]+) - ([0-9]{4}-[0-9]{2}-[0-9]{2})$/) {
            my @version = ($1, $2, $3);
            my $date = $4;
            if (@above) {
              my ($v, $d) = @above;
              my $order = $version[0] <=> $v->[0] || $version[1] <=> $v->[1] || $version[2] <=> $v->[2];
              refuse($where, "version " . join(".", @version) . " is not below the version above it, " . join(".", @$v)
                . "; sections go newest first, each version once") if $order >= 0;
              refuse($where, "dated $date, after the version above it ($d)") if $date gt $d;
            }
            @above = ([@version], $date);
          } else {
            refuse($where, "a section heading that is not \"## <major>.<minor>.<patch> - <YYYY-MM-DD>\"");
          }
        }
      }
      # A Markdown link in code is an example of one.
      (my $prose = $line) =~ s/`[^`]*`//g;
      while ($prose =~ /\]\(([^)\s]+)(?:\s+"[^"]*")?\)|\b(?:src|srcset)="([^"]+)"/g) {
        my $target = $1 // $2;
        next if $target =~ m{^(?:[a-z][a-z0-9+.-]*:|#|<)}i;
        $target =~ s/[#?].*$//;
        next if $target eq "";
        my $resolved = $target =~ m{^/} ? normalize($target) : normalize("$base/$target");
        refuse($where, "links to $target, which the repository does not hold")
          unless defined $resolved && ($present{$resolved} || $resolved eq "");
      }
    }
  }
  # Each release page takes its notes from this file (scripts/publish-release.sh).
  refuse("CHANGELOG.md", "missing; it holds each published version\x27s notes") unless $present{"CHANGELOG.md"};
  exit $bad;
' || ok=1

if [ "$SECRETS" = 1 ]; then
  command -v gitleaks >/dev/null || { echo "private: --secrets needs gitleaks on PATH" >&2; exit 1; }
  # The tracked files alone, in a scratch folder: a build folder isn't about to be published.
  scan="$(mktemp -d "${TMPDIR:-/tmp}/overcoil-secrets.XXXXXX")"
  trap 'rm -rf "$scan"' EXIT
  git ls-files -z | tar --null -T - -cf - | tar -xf - -C "$scan"
  if ! gitleaks dir --no-banner --redact --exit-code 1 -l error --config scripts/gitleaks.toml "$scan"; then
    echo "private: gitleaks found a secret" >&2
    ok=1
  fi
fi
exit "$ok"
