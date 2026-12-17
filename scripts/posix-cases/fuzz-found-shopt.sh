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