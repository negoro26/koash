#### umask prints and sets the mask in octal and symbolic form
umask 022; umask; umask -S; umask -p; umask -pS
umask 077; umask; umask -S
umask 0027; umask
umask -S 022; umask

#### umask symbolic modes edit the permissions that stay allowed
umask 022; umask u=rwx,g=rx,o=rx; umask
umask 077; umask u+w; umask
umask 077; umask g=u; umask -S
umask a-w; umask
umask 077; umask o=u; umask
umask 027; umask u+x,go+r; umask -S
umask 022; umask go-rx,u=r; umask -S
umask 022; umask a=; umask
umask 022; umask +w; umask
umask 022; umask u=x+r; umask
umask 022; umask u=rwxst; umask

#### umask rejects malformed modes without changing the mask
umask 022
umask 999; echo $?
umask 0888; echo $?
umask 0o22; echo $?
umask u=z; echo $?
umask u; echo $?
umask u=rw,; echo $?
umask ,; echo $?
umask -x; echo $?
umask

#### umask applies to files and directories the shell and its children create
umask 077
: > f; mkdir d; /usr/bin/touch g; /bin/sh -c ': > h'
/usr/bin/stat -c '%a %n' f d g h
umask 022
: > i; mkdir e
/usr/bin/stat -c '%a %n' i e
/bin/sh -c 'umask'

#### umask changes stay inside subshells and command substitutions
umask 022
( umask 077; umask )
umask
x=$(umask 027; umask); echo $x
umask
{ umask 077; }; umask
