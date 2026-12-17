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
shopt -s | grep -v expand_aliases

#### shopt-unset-without-names-lists-disabled-options
shopt -u | grep -v expand_aliases

#### shopt-listing-follows-changes
shopt -s dotglob nullglob
shopt -s | grep -E 'dotglob|nullglob'
shopt -u | grep -E 'dotglob|nullglob'
shopt -u dotglob
shopt -s | grep dotglob
shopt -u | grep dotglob
