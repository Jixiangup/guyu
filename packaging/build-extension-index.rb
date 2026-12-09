require 'json'
require 'open3'

VERSION = /\Av(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)\z/

# Use GitHub's release metadata as the source of historic versions.
def github(*arguments)
  output, status = Open3.capture2('gh', *arguments)
  abort "GitHub 请求失败 (#{status.exitstatus})" unless status.success?

  output
end

repository, output_path = ARGV
abort '缺少 GitHub 仓库或索引输出路径' unless repository && output_path
releases = JSON.parse(github('api', '--paginate', '--slurp', "repos/#{repository}/releases?per_page=100")).flatten
stable = releases.map do |release|
  tag = release.fetch('tag_name')
  match = VERSION.match(tag)
  next unless match && !release.fetch('draft') && !release.fetch('prerelease')
  next unless release.fetch('assets').any? { |asset| asset.fetch('name') == 'extensions.json' }

  [match.captures.map(&:to_i), release]
end.compact.sort_by(&:first)
abort '没有已发布的扩展产物' if stable.empty?

entries = {}
stable.each do |_, release|
  tag = release.fetch('tag_name')
  assets = release.fetch('assets').to_h { |asset| [asset.fetch('name'), asset] }
  manifest = JSON.parse(github('release', 'download', tag, '--repo', repository, '--pattern', 'extensions.json', '--output', '-'))
  abort "#{tag} 的扩展元数据版本不受支持" unless manifest.fetch('schema_version') == 1

  manifest.fetch('extensions').each do |extension|
    name = extension.fetch('name')
    versions = extension.fetch('versions')
    unless versions.length == 1 && versions.first.fetch('version') == tag.delete_prefix('v')
      abort "#{tag} 的扩展版本无效 #{name}"
    end

    version = versions.first
    { 'manifest' => "#{name}.manifest.yaml", 'wasm' => "#{name}.wasm" }.each do |kind, filename|
      asset = assets.fetch(filename)
      metadata = version.fetch(kind)
      unless asset.fetch('state') == 'uploaded' && asset.fetch('size') == metadata.fetch('size') && asset.fetch('digest') == "sha256:#{metadata.fetch('sha256')}"
        abort "#{tag} 的扩展产物与元数据不符 #{filename}"
      end
    end

    entry = entries[name] ||= { 'name' => name, 'versions' => [] }
    entry['label'] = extension.fetch('label')
    entry.fetch('versions').unshift(version)
  end
end
index = { schema_version: 1, extensions: entries.sort.map(&:last) }
File.write(output_path, JSON.pretty_generate(index) + "\n")
puts stable.last.last.fetch('tag_name')
