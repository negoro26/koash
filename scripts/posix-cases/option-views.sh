#### option-views dollar-dash is derived from the option table
echo $-
set -e; echo $-
set -u; echo $-
set -f; echo $-
set -C; echo $-
set +e +u +f +C; echo $-
set -o noclobber -o errexit; echo $-
set +o noclobber; echo $-

#### option-views interactive-comments is one option for set and shopt
shopt interactive_comments; echo rc=$?
set -o | grep interactive-comments
set +o interactive-comments 2>/dev/null
shopt interactive_comments; echo rc=$?
shopt -q interactive_comments; echo rc=$?
set -o | grep interactive-comments
shopt -s interactive_comments
shopt interactive_comments
set -o | grep interactive-comments
set +o | grep interactive-comments
shopt -u interactive_comments
set -o | grep interactive-comments
set +o | grep interactive-comments

#### option-views set +o prints commands that restore the options
set -o noclobber -o errexit
saved=$(set +o)
set +o noclobber +o errexit
echo $-
eval "$saved"
echo $-
set +o | grep '^set [-+]o ' | wc -l
set +o | grep -E '^set [-+]o (errexit|noclobber|pipefail)$'

#### option-views SHELLOPTS lists the enabled set -o options
echo $SHELLOPTS
set -o errexit; echo $SHELLOPTS
set -o noclobber -o nounset -o pipefail; echo $SHELLOPTS
set +o errexit; echo $SHELLOPTS
(echo $SHELLOPTS)
SHELLOPTS=x 2>/dev/null; echo rc=$?

#### option-views BASHOPTS lists the enabled shopt options
shopt -u globstar expand_aliases
echo $BASHOPTS
shopt -s dotglob nullglob; echo $BASHOPTS
shopt -u dotglob; echo $BASHOPTS
shopt -u interactive_comments; echo $BASHOPTS
shopt -s interactive_comments
BASHOPTS=x 2>/dev/null; echo rc=$?
