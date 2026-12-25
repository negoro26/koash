#### a limit set without -S or -H can not be raised again
ulimit -n 200; ulimit -Sn; ulimit -Hn; ulimit -n 300 2>/dev/null; echo "$?"; ulimit -n; (ulimit -n 300) 2>/dev/null; echo "$?"

#### -S lowers only the soft limit and it can go back up to the hard one
ulimit -Hn 300; ulimit -Sn 100; ulimit -n; ulimit -Hn; ulimit -S -n 250; ulimit -n; ulimit -Sn hard; ulimit -n; ulimit -Sn 301 2>/dev/null; echo "$?"

#### programs started by the shell get both limits
ulimit -n 200; /bin/sh -c 'ulimit -Sn; ulimit -Hn'; ulimit -Sn 90; /bin/sh -c 'ulimit -Sn; ulimit -Hn'

#### a limit set in a subshell ends with it
ulimit -Hn 400; (ulimit -n 200; ulimit -Hn; /bin/sh -c 'ulimit -Hn'); ulimit -Hn; /bin/sh -c 'ulimit -Hn'; x=$(ulimit -n 100; ulimit -Hn); echo "$x $(ulimit -Hn)"

#### the hard limit can not go below the soft one
ulimit -Sn 200; ulimit -Hn 100 2>/dev/null; echo "$?"; ulimit -Hn 200; ulimit -Hn; ulimit -n soft; ulimit -n

#### the flags come before the letter, and a letter takes the text joined to it
ulimit -Sn 210; ulimit -Sn; ulimit -S -n; ulimit -n205; ulimit -n; ulimit -SHn; ulimit -nS 2>/dev/null; echo "$?"; ulimit -cn 2>/dev/null; echo "$?"

#### several limits in one call, bad values and bad options
ulimit -c 0 -n 201; ulimit -n; ulimit -c; ulimit -Q 2>/dev/null; echo "$?"; ulimit -n x 2>/dev/null; echo "$?"; ulimit -p 3 2>/dev/null; echo "$?"; ulimit -n 100 200; echo "$?"; ulimit 7; ulimit; ulimit -Hf
