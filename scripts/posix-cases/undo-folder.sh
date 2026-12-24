#### a changed file leaves only itself in the directory
echo one > f; echo two > f; ls -A; ls -A | wc -l

#### find sees no folder it was not told about
mkdir d; echo one > d/f; echo two > d/f; find . | sort

#### rmdir removes a directory whose last file was just removed
mkdir d; cd d; echo one > f; echo two > f; rm f; ls -A; cd ..; rmdir d; echo $?; ls -A

#### a subshell in its own directory leaves it empty
mkdir d; (cd d; echo one > f; echo two > f; rm f); rmdir d && echo gone

#### cp -r of the current directory copies only the user's files
mkdir src out; cd src; echo one > f; echo two > f; cp -r . ../out; cd ..; find out | sort

#### tar of the current directory holds only the user's files
mkdir src; cd src; echo one > f; echo two > f; tar cf ../a.tar .; tar tf ../a.tar | sort

#### a script leaves nothing next to the files it changed
printf 'echo one > f\necho two > f\nrm f\nls -A\n' > s
mkdir d; cd d; . ../s; ls -A | wc -l

#### a background group leaves nothing behind
echo one > f; { echo two > f; rm f; } & wait; ls -A | wc -l
