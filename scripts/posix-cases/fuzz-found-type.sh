#### type-text-forms-for-builtin-function-file
type cd
f() { -1; }
type f
type sed

#### type-t-missing-is-silent
type -t nonexistent-command-xyz; echo rc=$?

#### type-alias-text-form
alias ll='ls -la'
type ll