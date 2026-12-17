#### find-default-start-searches-dot
mkdir -p d1/sa d2/sb
find -type d | sort

#### find-accepts-multiple-start-paths
mkdir -p d1/sa d2/sb
find d1 d2 -type d | sort

#### find-default-start-prints-dot-and-prefixed-paths
: > leaf.txt
find | sort