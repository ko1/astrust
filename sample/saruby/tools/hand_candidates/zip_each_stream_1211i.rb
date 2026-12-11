# Enumerable#zip reads a non-Array argument with #next (an abandoned one never runs its ensure);
# Array#zip reaches #each through method_missing
class S
  include Enumerable
  attr_reader :log
  def initialize = @log = []
  def each
    return to_enum(:each) unless block_given?
    begin
      3.times { |i| @log << i; yield i }
    ensure
      @log << :ens
    end
  end
end
s = S.new; p s.zip(s.lazy.map { _1 }); p s.log
s = S.new; p s.zip(s.to_enum); p s.log
s = S.new; p s.zip([7, 8]); p s.log
s = S.new; r = []; s.zip(s.to_enum) { r << _1 }; p r, s.log
mm = Object.new; def mm.method_missing(*) = nil
p [1, 2].zip(mm)
p((S.new.zip(Object.new) rescue $!.class))
p(([1].zip(Object.new) rescue $!.message))
