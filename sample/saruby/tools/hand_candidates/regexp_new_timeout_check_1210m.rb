# Regexp.new(timeout:) is validated like Regexp.timeout=; unknown keywords are refused
def t(*a, **k) = (r = Regexp.new(*a, **k); [r.inspect, r.timeout]) rescue [$!.class, $!.message]
p t("a", timeout: 2)
p t("a", timeout: nil)
p t("a", timeout: 0)
p t("a", timeout: -1)
p t("a", timeout: 0.0)
p t("a", timeout: "1")
p t("a", timeout: Object.new).first
p t(/a/, foo: 1)
p t("a", timeout: 1, bar: 2)
