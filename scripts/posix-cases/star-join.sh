#### an unquoted star is joined with the first IFS character where nothing splits
IFS=,; set -- a b; a=(1 2); x=$*; echo "$x"; x=${a[*]}; echo "$x"; x=$@; echo "$x"; x=${a[@]}; echo "$x"; x="$*"; echo "$x"
export V=$*; echo "$V"; declare w=$*; echo "$w"; f() { local p=$*; echo "$p"; }; f x y; y=${none:-$*}; echo "$y"
case $* in a,b) echo star;; esac; [[ $* == a,b ]] && echo test; case $@ in 'a b') echo at;; esac; cat <<< $@
x=${*/a/z}; echo "$x"; x=${*:1:2}; echo "$x"; x=${@^^}; echo "$x"; x=pre$*post; echo "$x"
IFS=$'\n'; x=$*; echo "$x"; x=$@; echo "$x"; IFS=; x=$*; echo "$x"; x=$@; echo "$x"
IFS=', '; x=$*; echo "$x"; unset IFS; x=$*; echo "$x"; echo "$(IFS=+; echo "$*")"

#### an unquoted list keeps empty words when IFS starts with a visible character
p() { printf '[%s]' "$@"; echo; }
IFS=,; set -- a '' b; p $*; p $@; p "$@"; p "$*"; a=(a '' b); p ${a[*]}; p ${a[@]}; p "${a[@]}"
set -- 'x,' z; p $*; p $@; set -- '' a; p $*; set -- a ''; p $*; p "$@"; set -- 'x,y' z; p $*; p x$*y; p "x$@y"; set -- ''; p $*; p "$@"; set --; p $*; p "$@"
IFS=ab; set a b; p $*; p $@; IFS=:; set -- a:b c; p x$*y; p $*

#### an unquoted list drops empty words when IFS starts with a space or is empty
p() { printf '[%s]' "$@"; echo; }
set -- a '' b; p $*; p $@; p "$@"; IFS=' ,'; p $*; p $@; IFS=; p $*; p $@; set -- 'a b' '' c; p $*; p x$@y; IFS=$'\n,'; p $*
IFS=,; set -- a b c; for i in $*; do echo "<$i>"; done; a=($*); echo ${#a[@]}; echo $*
