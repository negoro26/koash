#### write path rm removes a link and never its target
mkdir real; echo keep > real/f; ln -s real/f lnk; ln -s real dlnk
rm lnk; echo rc=$?
[ -e lnk ] || [ -L lnk ] || echo link-gone
cat real/f
rm dlnk; echo rc=$?
[ -d real ] && echo dir-kept

#### write path rm -r never descends into a linked directory
mkdir tree outside; echo precious > outside/f; ln -s ../outside tree/out; echo x > tree/own
rm -r tree; echo rc=$?
[ -e tree ] || echo tree-gone
cat outside/f

#### write path mkdir -p and redirections work through a relative link
mkdir real; ln -s real alias
mkdir -p alias/a/b; echo rc=$?
echo hi > alias/a/b/f; cat real/a/b/f
echo more >> alias/a/b/f; cat real/a/b/f
printf 'x\n' | tee alias/t >/dev/null; cat real/t

#### write path cp -rp keeps modes and mtimes of a tree
mkdir -p src/sub; echo a > src/f; echo b > src/sub/g; chmod 640 src/f; chmod 750 src/sub
touch -d '2001-02-03 04:05:06' src/f; touch -d '2002-03-04 05:06:07' src/sub
cp -rp src dst; echo rc=$?
stat -c '%a %Y' dst/f dst/sub
cat dst/f dst/sub/g

#### write path cp -r copies symlinks as links and mv renames over them
mkdir src; echo a > src/f; ln -s f src/l
cp -r src dst; echo rc=$?
[ -L dst/l ] && echo copied-as-link
cat dst/l
echo new > n; mv n dst/f; cat dst/f

#### write path mv of a directory moves the tree
mkdir -p d/s; echo a > d/s/f; mv d e; echo rc=$?
[ -e d ] || echo old-gone
cat e/s/f
