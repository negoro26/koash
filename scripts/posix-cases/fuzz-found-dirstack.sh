#### dirs-abbreviates-home
dirs

#### dirs-abbreviates-home-in-stack
R=$PWD
mkdir -p sub
pushd sub > /dev/null
dirs | /usr/bin/sed "s|$R|ROOT|g"