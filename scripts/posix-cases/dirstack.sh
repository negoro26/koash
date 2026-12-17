#### dirstack pushd popd cd and the resulting stack
R=$PWD
mkdir -p a/sub b c 'dir with space' noperm; : > file; : > x; chmod 755 x; chmod 0 noperm; ln -s a link
norm() { /usr/bin/sed "s|$R|ROOT|g"; }
show() { [ $1 -eq 0 ] && echo rc=0 || echo rc=nonzero; echo "$PWD|$OLDPWD"; pwd; while popd > /dev/null 2>&1; do pwd; done; }
( { pushd a; pushd b; pushd c; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd b; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd ../b; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd; pushd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd b; pushd; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd; } > /dev/null 2>&1; show $? ) | norm
( { popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd nonexistent; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd nonexistent; dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd file; } > /dev/null 2>&1; show $? ) | norm
( { pushd a/sub; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd sub; pushd ..; pushd ..; } > /dev/null 2>&1; show $? ) | norm
( { pushd .; } > /dev/null 2>&1; show $? ) | norm
( { pushd ..; } > /dev/null 2>&1; show $? ) | norm
( { pushd a/..; } > /dev/null 2>&1; show $? ) | norm
( { pushd a/../b; } > /dev/null 2>&1; show $? ) | norm
( { pushd ./a/./sub/../sub; } > /dev/null 2>&1; show $? ) | norm
( { pushd link; } > /dev/null 2>&1; show $? ) | norm
( { pushd link/sub; } > /dev/null 2>&1; show $? ) | norm
( { pushd link; pushd ..; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd link; } > /dev/null 2>&1; show $? ) | norm
( { pushd /; } > /dev/null 2>&1; show $? ) | norm
( { pushd /; pushd /tmp; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a b; } > /dev/null 2>&1; show $? ) | norm
( { popd a; } > /dev/null 2>&1; show $? ) | norm
( { cd a; pushd ../b; popd; } > /dev/null 2>&1; show $? ) | norm
( { cd a; pushd ../b; pushd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; cd sub; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; cd sub; popd; dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; cd /; popd; } > /dev/null 2>&1; show $? ) | norm
( { dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; cd -; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd b; cd -; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; popd; cd -; } > /dev/null 2>&1; show $? ) | norm
( { cd a; cd -; pushd b; } > /dev/null 2>&1; show $? ) | norm
( { cd a; dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd b; dirs; popd; dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a && pushd b && popd && popd && dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd nonexistent || dirs; } > /dev/null 2>&1; show $? ) | norm
( { popd || dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd b; pushd c; popd; popd; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd 'dir with space'; } > /dev/null 2>&1; show $? ) | norm
( { pushd 'dir with space'; pushd a; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd ../b; rm -r ../a; popd; dirs; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd ../b; rm -r ../a; popd; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd ''; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd ''; } > /dev/null 2>&1; show $? ) | norm
( { pushd noperm; } > /dev/null 2>&1; show $? ) | norm
( { pushd a; pushd ../noperm; dirs; } > /dev/null 2>&1; show $? ) | norm
( { cd noperm; } > /dev/null 2>&1; show $? ) | norm
( { cd a; pushd -; } > /dev/null 2>&1; show $? ) | norm
( { cd a; pushd -; pushd -; popd; } > /dev/null 2>&1; show $? ) | norm
( { cd a; pushd ../b; pushd -; popd; } > /dev/null 2>&1; show $? ) | norm
( { pushd -; } > /dev/null 2>&1; show $? ) | norm
( { CDPATH=$PWD/a; pushd c; popd; } > /dev/null 2>&1; show $? ) | norm
chmod 700 noperm

#### dirstack CDPATH 1
R=$PWD
mkdir -p a/sub b c 'dir with space' noperm; : > file; : > x; chmod 755 x; chmod 0 noperm; ln -s a link
norm() { /usr/bin/sed "s|$R|ROOT|g"; }
show() { [ $1 -eq 0 ] && echo rc=0 || echo rc=nonzero; echo "$PWD|$OLDPWD"; pwd; while popd > /dev/null 2>&1; do pwd; done; }
( { CDPATH=$PWD/a; cd b; pushd sub; } > /dev/null 2>&1; show $? ) | norm
chmod 700 noperm

#### dirstack CDPATH 2
R=$PWD
mkdir -p a/sub b c 'dir with space' noperm; : > file; : > x; chmod 755 x; chmod 0 noperm; ln -s a link
norm() { /usr/bin/sed "s|$R|ROOT|g"; }
show() { [ $1 -eq 0 ] && echo rc=0 || echo rc=nonzero; echo "$PWD|$OLDPWD"; pwd; while popd > /dev/null 2>&1; do pwd; done; }
( { CDPATH=$PWD/a; cd b; pushd sub; popd; } > /dev/null 2>&1; show $? ) | norm
chmod 700 noperm

#### dirstack cd and pushd search CDPATH and cd prints the directory it chose
R=$PWD
mkdir -p a/sub b/sub x
norm() { /usr/bin/sed "s|$R|ROOT|g"; }
( CDPATH=$R/a; cd b; cd sub; echo "$PWD|$OLDPWD" ) | norm
( CDPATH=$R/a:; cd b; cd sub; echo "$PWD" ) | norm
( CDPATH=:$R/a; cd b; cd sub; echo "$PWD" ) | norm
( CDPATH=$R/missing:$R/a; cd b; cd sub; echo "$PWD" ) | norm
( CDPATH=$R/a; cd b; cd ./sub; echo "$PWD" ) | norm
( CDPATH=$R/a; cd b; pushd sub > /dev/null; echo "$PWD|$OLDPWD"; popd > /dev/null; echo "$PWD" ) | norm
( CDPATH=$R/a; cd b; pushd ./sub > /dev/null; echo "$PWD" ) | norm
( CDPATH=$R/a; pushd x > /dev/null 2>&1; echo "rc=$? $PWD" ) | norm
( CDPATH=$R/a; pushd nowhere > /dev/null 2>&1; echo "rc=$? $PWD" ) | norm
