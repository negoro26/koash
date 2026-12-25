#### a script without an interpreter line runs in the shell
printf 'echo "plain $1 $#"; exit 3\n' > h; chmod +x h; ./h a b; echo "$?"; x=$(./h c); echo "$? $x"; ./h d | cat; ./h e & wait $!; echo "$?"; (exec ./h f); echo "$?"

#### it is found on PATH and knows its name
mkdir bin; printf 'echo "${0##*/}" "$@"\n' > bin/tool; chmod +x bin/tool; PATH=$PWD/bin:$PATH; tool 1 '2 3'; echo in | tool x; printf 'cat; echo end\n' > bin/reader; chmod +x bin/reader; echo input | reader

#### only exported variables reach it, and nothing comes back
a=1; export b=2; printf 'echo "[$a][$b]"; b=9; cd /\n' > h; chmod +x h; ./h; echo "$b"; c=5 ./h; [[ $PWD != / ]] && echo stays

#### an empty script, a comment first and a missing interpreter
: > e; chmod +x e; ./e; echo "$?"; printf '# comment\necho two\n' > c; chmod +x c; ./c; printf '#!/nonexistent\n' > g; chmod +x g; ./g 2>/dev/null; echo "$?"; g 2>/dev/null; echo "$?"

#### a file that is neither a program nor text is refused
printf 'ab\0c\n' > z; chmod +x z; ./z 2>/dev/null; echo "$?"; printf 'echo no\n' > n; ./n 2>/dev/null; echo "$?"
