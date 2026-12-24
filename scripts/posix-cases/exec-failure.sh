#### exec of a single word replaces the shell
(exec true; echo no); echo $?; (exec false; echo no); echo $?
printf '#!/bin/sh\necho ran\nexit 6\n' > app; chmod +x app; (exec ./app; echo no); echo $?; x=$(exec ./app; echo no); echo "$x $?"

#### exec of a missing or unusable program ends the shell
(exec nosuch; echo no) 2>/dev/null; echo $?; (exec nosuch || echo no; echo no) 2>/dev/null; echo $?
(exec /etc/passwd; echo no) 2>/dev/null; echo $?; (exec /tmp; echo no) 2>/dev/null; echo $?
x=$(exec nosuch 2>/dev/null; echo no); echo "[$x] $?"

#### also from a function, eval and with a redirection
f() { exec nosuch; echo no; }; (f; echo no) 2>/dev/null; echo $?
(eval 'exec nosuch'; echo no) 2>/dev/null; echo $?; (command exec nosuch; echo no) 2>/dev/null; echo $?
(exec nosuch > out; echo no) 2>/dev/null; echo $?; ls out

#### the EXIT trap still runs
trap 'echo bye $?' EXIT; exec nosuch 2>/dev/null; echo no

#### execfail keeps the shell
shopt -s execfail; exec nosuch 2>/dev/null; echo "$? here"

#### exec without a command only applies redirections
exec 3>f; echo x >&3; exec 3>&-; cat f; exec; echo $?
