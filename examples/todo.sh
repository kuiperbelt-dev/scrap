#!/bin/sh
# A shell script that owns one thing. The state is a file next to the title in TODO_FILE.
#
#   scrap serve org.example.Todo ./todo.sh &
#   scrap info scrap://org.example.Todo/milk
#   scrap run  scrap://org.example.Todo/milk done on
state=${TODO_FILE:-/tmp/todo-example}
[ "$2" = milk ] || { echo "$2" >&2; exit 3; }
case $1 in
info)
    if [ -e "$state" ]; then done=true; else done=false; fi
    cat <<JSON
{"card": 1, "link": "scrap://org.example.Todo/milk", "title": "Buy milk",
 "parts": [{"component": "CheckBox", "id": "done", "label": "Done", "value": $done}]}
JSON
    ;;
show) echo "todo: opening $2" >&2 ;;
run) if [ "$4" = on ]; then : > "$state"; else rm -f "$state"; fi ;;
esac
