#### heredoc-on-loop-feeds-pipeline-stage
for t in 1 2; do cat; done <<EOF | tr a-z A-Z
loop heredoc
EOF

#### heredoc-on-group-feeds-pipeline-stage
{ cat; } <<EOF | tr a-z A-Z
group heredoc
EOF

#### heredoc-on-subshell-feeds-pipeline-stage
( cat ) <<EOF | tr a-z A-Z
subshell heredoc
EOF

#### heredoc-on-if-feeds-pipeline-stage
if true; then cat; fi <<EOF | tr a-z A-Z
if heredoc
EOF

#### heredoc-on-while-read-feeds-pipeline-stage
while read -r l; do printf '[%s]\n' "$l"; done <<EOF | cat
one
two
EOF

#### heredoc-dash-continuation-keeps-tab-of-joined-line
cat <<-EOF
	a\
	b
	EOF

#### redirect-to-split-word-is-ambiguous
f="a b"
echo x > $f
echo "rc=$?"
ls | tr '\n' '|'
echo

#### last-pipeline-stage-read-runs-in-subshell
echo "a b" | read x y
echo "[${x-unset}]"
