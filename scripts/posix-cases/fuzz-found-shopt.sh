#### shopt-lists-bash-options-with-state
shopt dotglob nullglob nocaseglob lastpipe failglob execfail compat31

#### shopt-accepts-valid-bash-options
shopt -s nocaseglob; echo rc=$?
shopt -u nocaseglob; echo rc=$?

#### shopt-rejects-names-outside-bash-options
shopt -s not_a_real_option_x 2>/dev/null; echo rc=$?

#### shopt-supported-options-reflect-state
shopt -s dotglob
shopt dotglob
shopt -u dotglob
shopt dotglob
#### shopt-set-without-names-lists-enabled-options
## koa-divergence: globstar defaults on in koa so ** expands recursively, as in zsh; bash defaults it off
## koa-stdout: checkwinsize        	on
## koa-stdout: cmdhist             	on
## koa-stdout: complete_fullquote  	on
## koa-stdout: extquote            	on
## koa-stdout: force_fignore       	on
## koa-stdout: globasciiranges     	on
## koa-stdout: globskipdots        	on
## koa-stdout: globstar            	on
## koa-stdout: hostcomplete        	on
## koa-stdout: interactive_comments	on
## koa-stdout: patsub_replacement  	on
## koa-stdout: progcomp            	on
## koa-stdout: promptvars          	on
## koa-stdout: sourcepath          	on
## koa-status: 0
shopt -s | grep -v expand_aliases

#### shopt-unset-without-names-lists-disabled-options
## koa-divergence: globstar defaults on in koa so ** expands recursively, as in zsh; bash defaults it off
## koa-stdout: array_expand_once   	off
## koa-stdout: assoc_expand_once   	off
## koa-stdout: autocd              	off
## koa-stdout: bash_source_fullpath	off
## koa-stdout: cdable_vars         	off
## koa-stdout: cdspell             	off
## koa-stdout: checkhash           	off
## koa-stdout: checkjobs           	off
## koa-stdout: compat31            	off
## koa-stdout: compat32            	off
## koa-stdout: compat40            	off
## koa-stdout: compat41            	off
## koa-stdout: compat42            	off
## koa-stdout: compat43            	off
## koa-stdout: compat44            	off
## koa-stdout: direxpand           	off
## koa-stdout: dirspell            	off
## koa-stdout: dotglob             	off
## koa-stdout: execfail            	off
## koa-stdout: extdebug            	off
## koa-stdout: extglob             	off
## koa-stdout: failglob            	off
## koa-stdout: gnu_errfmt          	off
## koa-stdout: histappend          	off
## koa-stdout: histreedit          	off
## koa-stdout: histverify          	off
## koa-stdout: huponexit           	off
## koa-stdout: inherit_errexit     	off
## koa-stdout: lastpipe            	off
## koa-stdout: lithist             	off
## koa-stdout: localvar_inherit    	off
## koa-stdout: localvar_unset      	off
## koa-stdout: login_shell         	off
## koa-stdout: mailwarn            	off
## koa-stdout: no_empty_cmd_completion	off
## koa-stdout: nocaseglob          	off
## koa-stdout: nocasematch         	off
## koa-stdout: noexpand_translation	off
## koa-stdout: nullglob            	off
## koa-stdout: progcomp_alias      	off
## koa-stdout: restricted_shell    	off
## koa-stdout: shift_verbose       	off
## koa-stdout: varredir_close      	off
## koa-stdout: xpg_echo            	off
## koa-status: 0
shopt -u | grep -v expand_aliases

#### shopt-listing-follows-changes
shopt -s dotglob nullglob
shopt -s | grep -E 'dotglob|nullglob'
shopt -u | grep -E 'dotglob|nullglob'
shopt -u dotglob
shopt -s | grep dotglob
shopt -u | grep dotglob

#### shopt-failglob-errors-on-unmatched-glob
shopt -s failglob
echo before *.nomatch; echo same-line
echo next-line

#### shopt-failglob-contexts
shopt -s failglob
for f in *.nomatch; do echo $f; done
echo next
x=*.nomatch; echo "x=$x"
echo "*.nomatch" '*.nomatch' \*.nomatch
touch a.txt; echo *.txt
case *.nomatch in x) :;; esac; echo ok
[[ a == *.nomatch ]]; echo rc=$?

#### shopt-failglob-wins-over-nullglob
shopt -s failglob nullglob
echo *.nomatch
echo next
shopt -u failglob
echo *.nomatch end

#### shopt-failglob-subshell-keeps-going
shopt -s failglob
(echo *.nomatch; echo in-sub); echo "sub=$?"
if echo *.nomatch; then echo yes; fi; echo same-line
echo next-line

#### shopt-failglob-off-keeps-pattern
shopt -s failglob
shopt -u failglob
echo *.nomatch; echo rc=$?

#### shopt-nocaseglob-matches-any-case
shopt -s nocaseglob
mkdir Dir; touch Dir/FileA fileb
echo dir/file* *EB [f]ileb d*/f* ./F*
shopt -u nocaseglob
echo *EB [f]ileb d*/f*

#### shopt-nocasematch-case-and-conditionals
shopt -s nocasematch
case ABC in abc) echo case-yes;; *) echo case-no;; esac
case B in [a-c]) echo class;; esac
case x in "X") echo quoted;; esac
[[ ABC == abc ]] && echo eq
[[ ABC != abc ]] || echo ne
[[ B == [a-c] ]] && echo class
[[ ABC =~ b ]] && echo "re ${BASH_REMATCH[0]}"
shopt -u nocasematch
case ABC in abc) echo wrong;; *) echo off;; esac
[[ ABC =~ b ]] || echo off-re

#### shopt-nocasematch-pattern-replacement-only
shopt -s nocasematch
v=ABC
echo "${v/b/x}" "${v//[a-b]/x}" "${v/#a/x}" "${v/%c/x}"
echo "${v#a}" "${v%c}" "${v^^b}"
arr=(Ab ab); echo "${arr[@]/a/-}"

#### shopt-patsub-replacement-ampersand
v=abcabc
echo "${v/b/[&]}" "${v/b/[\&]}" "${v//b/<&&>}" "${v/b/"&"}"
echo "${v/#a/&&}" "${v/%c/&-}" "${v/b/\\&}" "${v/b/\\\\}"
rep='x&y'
echo "${v/b/$rep}" "${v//[ab]/($rep)}"
arr=(ab bb); echo "${arr[@]/b/[&]}" "${arr[*]//b/&&}"
set -- ab cb; echo "${@/b/&.}"
shopt -u patsub_replacement
echo "${v/b/[&]}" "${v//b/<&&>}"
shopt -s patsub_replacement
echo "${v/b/[&]}"

#### shopt-xpg-echo-interprets-escapes
shopt -s xpg_echo
echo "a\nb"; echo -E "a\nb"; echo -n "a\tb"; echo
shopt -u xpg_echo
echo "a\nb"; echo -e "a\nb"

#### shopt-shift-verbose-reports-range-error
set -- 1
shift 2; echo rc=$?
shopt -s shift_verbose
shift 2; echo rc=$?
shift; echo rc=$?
shift; echo rc=$?

#### shopt-inherit-errexit-in-command-substitution
set -e
x=$(false; echo hi); echo "x=$x"
shopt -s inherit_errexit
x=$(echo a; true; echo b); echo "x=$x"
x=$(false; echo hi); echo "x=$x"
echo not-reached

#### shopt-cdable-vars-names-a-variable
mkdir -p a/b
v=a/b
cd v 2>/dev/null; echo rc=$?
shopt -s cdable_vars
cd v; echo rc=$?
cd /; cd nosuchvar 2>/dev/null; echo rc=$?

#### shopt-print-reusable-form
shopt -p dotglob nullglob; echo rc=$?
shopt -s dotglob
shopt -p dotglob; echo rc=$?
shopt -p -q dotglob; echo rc=$?
shopt -p | grep -E 'dotglob|nullglob|failglob|nocasematch'
shopt -s -p | grep -E 'dotglob|nullglob'
shopt -u -p | grep -E 'dotglob|nullglob'

#### shopt-set-options-with-o-flag
shopt -o errexit; echo rc=$?
shopt -po errexit pipefail; echo rc=$?
shopt -so errexit; echo rc=$?
shopt -o errexit; echo rc=$?
shopt -uo errexit; echo rc=$?
shopt -o | grep -E 'errexit|pipefail'
shopt -po | grep -E 'errexit|pipefail'
shopt -o nosuchoption 2>/dev/null; echo rc=$?

#### shopt-quiet-and-flag-errors
shopt -q dotglob; echo rc=$?
shopt -s dotglob
shopt -q dotglob nullglob; echo rc=$?
shopt -q dotglob; echo rc=$?
shopt -sq dotglob nullglob; echo rc=$?
shopt -s -u dotglob 2>/dev/null; echo rc=$?
shopt -x 2>/dev/null; echo rc=$?
shopt -q nosuchopt 2>/dev/null; echo rc=$?
shopt -- dotglob; echo rc=$?
shopt dotglob -q 2>/dev/null; echo rc=$?

#### shopt-refuses-lastpipe
## koa-divergence: koa does not implement lastpipe and refuses to turn it on; bash accepts it
## koa-stdout: rc=1
## koa-stdout: lastpipe            	off
## koa-stdout: rc=1
## koa-status: 0
shopt -s lastpipe; echo rc=$?
shopt lastpipe; echo rc=$?

#### shopt-refuses-compat-levels
## koa-divergence: koa does not implement bash compatibility levels and refuses to turn them on; bash accepts them
## koa-stdout: rc=1
## koa-stdout: rc=1
## koa-status: 0
shopt -s compat44; echo rc=$?
shopt -s compat31 compat40 2>/dev/null; echo rc=$?

#### shopt-refuses-interactive-only-options
## koa-divergence: koa has no history or completion options and refuses to change them; bash accepts them
## koa-stdout: rc=1
## koa-stdout: rc=1
## koa-stdout: rc=1
## koa-status: 0
shopt -s histappend; echo rc=$?
shopt -u hostcomplete; echo rc=$?
shopt -u checkwinsize; echo rc=$?

#### shopt-accepts-the-default-state-of-an-unimplemented-option
shopt -s checkwinsize; echo rc=$?
shopt -u lastpipe; echo rc=$?
shopt -s extquote globskipdots; echo rc=$?

#### shopt-failglob-exits-under-errexit
set -e
shopt -s failglob
echo ok
echo *.nomatch || true
echo not-reached

#### shopt-failglob-exits-under-errexit-in-condition
set -e
shopt -s failglob
if echo *.nomatch; then echo yes; fi
echo not-reached
